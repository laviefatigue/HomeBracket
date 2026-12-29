//! Atomic tournament, participant and match operations.
//!
//! Every mutation runs in exactly one BEGIN IMMEDIATE transaction (db.rs
//! Store::with_tx). Pairing is delegated to the hb-core engines: the store builds
//! an EngineContext from the committed rows, calls plan_initial / plan_next /
//! validate_result, and applies the returned plan or effect with plain SQL inside
//! the same transaction. Credentials (sessions, recovery codes) are purged with
//! hard DELETEs in the same transaction that concludes a tournament.

use std::collections::{BTreeMap, HashMap};

use hb_core::domain::{
    EngineContext, Entrant, Format, MatchId, MatchRecord, MatchStatus, Outcome, ParticipantId,
    ParticipantStatus, ResolvedBy, RoundId, RoundRecord, RoundStage, RoundStatus, SeatPlan,
    TournamentId, TournamentStatus,
};
use hb_core::dto::{
    AuditEventView, MatchSeatView, MatchView, ParticipantView, PresetView, PublicActiveEvent,
    PublicActiveResponse, RoundView, StandingRow, SubmissionView, TournamentSnapshot,
    TournamentSummary, TournamentView,
};
use hb_core::pairing::{
    ConfirmedOutcome, EngineError, FormatConfig, PairingEngine, RoundPlan, SingleEliminationEngine,
    SwissTopCutEngine,
};
use hb_core::validation::{
    validate_display_name, validate_preset_name, validate_reason, validate_series_tag,
    validate_swiss_rounds, validate_tables_count, validate_top_cut_size, validate_tournament_name,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::json;

use crate::security::{
    insert_participant_session, is_unique_violation, mint_recovery_token_tx, new_id, new_seed,
    sha256_hex,
};
use crate::{Store, StoreError};

// ---------------------------------------------------------------------------
// Wire-string mappings (hb-core enums letter for letter)
// ---------------------------------------------------------------------------

pub fn format_str(format: Format) -> &'static str {
    match format {
        Format::SwissTopCut => "SWISS_TOP_CUT",
        Format::SingleElimination => "SINGLE_ELIMINATION",
    }
}

pub fn state_str(state: TournamentStatus) -> &'static str {
    match state {
        TournamentStatus::Lobby => "LOBBY",
        TournamentStatus::InProgress => "IN_PROGRESS",
        TournamentStatus::Completed => "COMPLETED",
    }
}

pub fn stage_str(stage: RoundStage) -> &'static str {
    match stage {
        RoundStage::Swiss => "SWISS",
        RoundStage::TopCut => "TOP_CUT",
        RoundStage::Elimination => "ELIMINATION",
    }
}

pub fn round_status_str(status: RoundStatus) -> &'static str {
    match status {
        RoundStatus::Scheduled => "SCHEDULED",
        RoundStatus::Active => "ACTIVE",
        RoundStatus::Completed => "COMPLETED",
    }
}

pub fn match_status_str(status: MatchStatus) -> &'static str {
    match status {
        MatchStatus::Scheduled => "SCHEDULED",
        MatchStatus::Open => "OPEN",
        MatchStatus::PendingConfirm => "PENDING_CONFIRM",
        MatchStatus::Disputed => "DISPUTED",
        MatchStatus::Confirmed => "CONFIRMED",
        MatchStatus::Bye => "BYE",
        MatchStatus::Voided => "VOIDED",
    }
}

pub fn resolved_by_str(resolved_by: ResolvedBy) -> &'static str {
    match resolved_by {
        ResolvedBy::DualConfirm => "DUAL_CONFIRM",
        ResolvedBy::AdminOverride => "ADMIN_OVERRIDE",
        ResolvedBy::Bye => "BYE",
    }
}

pub fn participant_status_str(status: ParticipantStatus) -> &'static str {
    match status {
        ParticipantStatus::Registered => "REGISTERED",
        ParticipantStatus::Active => "ACTIVE",
        ParticipantStatus::Dropped => "DROPPED",
    }
}

fn parse_format(raw: &str) -> Result<Format, StoreError> {
    match raw {
        "SWISS_TOP_CUT" => Ok(Format::SwissTopCut),
        "SINGLE_ELIMINATION" => Ok(Format::SingleElimination),
        other => Err(StoreError::CorruptData(format!("unknown format {other}"))),
    }
}

fn parse_state(raw: &str) -> Result<TournamentStatus, StoreError> {
    match raw {
        "LOBBY" => Ok(TournamentStatus::Lobby),
        "IN_PROGRESS" => Ok(TournamentStatus::InProgress),
        "COMPLETED" => Ok(TournamentStatus::Completed),
        other => Err(StoreError::CorruptData(format!("unknown state {other}"))),
    }
}

fn parse_stage(raw: &str) -> Result<RoundStage, StoreError> {
    match raw {
        "SWISS" => Ok(RoundStage::Swiss),
        "TOP_CUT" => Ok(RoundStage::TopCut),
        "ELIMINATION" => Ok(RoundStage::Elimination),
        other => Err(StoreError::CorruptData(format!("unknown stage {other}"))),
    }
}

fn parse_round_status(raw: &str) -> Result<RoundStatus, StoreError> {
    match raw {
        "SCHEDULED" => Ok(RoundStatus::Scheduled),
        "ACTIVE" => Ok(RoundStatus::Active),
        "COMPLETED" => Ok(RoundStatus::Completed),
        other => Err(StoreError::CorruptData(format!(
            "unknown round status {other}"
        ))),
    }
}

fn parse_match_status(raw: &str) -> Result<MatchStatus, StoreError> {
    match raw {
        "SCHEDULED" => Ok(MatchStatus::Scheduled),
        "OPEN" => Ok(MatchStatus::Open),
        "PENDING_CONFIRM" => Ok(MatchStatus::PendingConfirm),
        "DISPUTED" => Ok(MatchStatus::Disputed),
        "CONFIRMED" => Ok(MatchStatus::Confirmed),
        "BYE" => Ok(MatchStatus::Bye),
        "VOIDED" => Ok(MatchStatus::Voided),
        other => Err(StoreError::CorruptData(format!(
            "unknown match status {other}"
        ))),
    }
}

fn parse_resolved_by(raw: &str) -> Result<ResolvedBy, StoreError> {
    match raw {
        "DUAL_CONFIRM" => Ok(ResolvedBy::DualConfirm),
        "ADMIN_OVERRIDE" => Ok(ResolvedBy::AdminOverride),
        "BYE" => Ok(ResolvedBy::Bye),
        other => Err(StoreError::CorruptData(format!(
            "unknown resolved_by {other}"
        ))),
    }
}

fn parse_participant_status(raw: &str) -> Result<ParticipantStatus, StoreError> {
    match raw {
        "REGISTERED" => Ok(ParticipantStatus::Registered),
        "ACTIVE" => Ok(ParticipantStatus::Active),
        "DROPPED" => Ok(ParticipantStatus::Dropped),
        other => Err(StoreError::CorruptData(format!(
            "unknown participant status {other}"
        ))),
    }
}

fn parse_outcome_str(raw: &str) -> Result<Outcome, StoreError> {
    match raw {
        "WIN" => Ok(Outcome::Win),
        "LOSS" => Ok(Outcome::Loss),
        other => Err(StoreError::CorruptData(format!("unknown outcome {other}"))),
    }
}

// ---------------------------------------------------------------------------
// Row structs + loaders
// ---------------------------------------------------------------------------

// Mirrors of the physical rows: every column is loaded even where the ops in
// this crate do not read it, so future ops never widen the SQL surface.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct TournamentRow {
    pub id: String,
    pub name: String,
    pub series_tag: Option<String>,
    pub format: String,
    pub state: String,
    pub registration_open: bool,
    pub round_count: u32,
    pub top_cut_size: Option<u32>,
    pub current_round: u32,
    pub seed: u64,
    pub max_participants: u32,
    pub tables_count: Option<u32>,
    pub revision: u64,
    pub preset_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    pub credential_purged_at: Option<i64>,
    pub archived_at: Option<i64>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct ParticipantRow {
    pub id: String,
    pub tournament_id: String,
    pub display_name: String,
    pub name_key: String,
    pub seed: u32,
    pub status: String,
    pub entry_round: u32,
    pub joined_at: i64,
    pub dropped_at: Option<i64>,
    pub anonymized_at: Option<i64>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct MatchRow {
    pub id: String,
    pub tournament_id: String,
    pub round_id: String,
    pub round_number: u32,
    pub match_index: u32,
    pub table_number: Option<u32>,
    pub status: String,
    pub next_match_id: Option<String>,
    pub next_slot: Option<u8>,
    pub winner_id: Option<String>,
    pub resolved_by: Option<String>,
    pub completed_at: Option<i64>,
    pub round_status: String,
    pub round_stage: String,
}

const TOURNAMENT_COLUMNS: &str = "id, name, series_tag, format, state, registration_open, round_count, top_cut_size, current_round, seed, max_participants, tables_count, revision, preset_id, created_at, updated_at, started_at, completed_at, credential_purged_at, archived_at";

fn tournament_row_from(row: &rusqlite::Row) -> rusqlite::Result<TournamentRow> {
    Ok(TournamentRow {
        id: row.get(0)?,
        name: row.get(1)?,
        series_tag: row.get(2)?,
        format: row.get(3)?,
        state: row.get(4)?,
        registration_open: row.get::<_, i64>(5)? != 0,
        round_count: row.get::<_, i64>(6)? as u32,
        top_cut_size: row.get::<_, Option<i64>>(7)?.map(|v| v as u32),
        current_round: row.get::<_, i64>(8)? as u32,
        seed: row.get::<_, i64>(9)? as u64,
        max_participants: row.get::<_, i64>(10)? as u32,
        tables_count: row.get::<_, Option<i64>>(11)?.map(|v| v as u32),
        revision: row.get::<_, i64>(12)? as u64,
        preset_id: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        started_at: row.get(16)?,
        completed_at: row.get(17)?,
        credential_purged_at: row.get(18)?,
        archived_at: row.get(19)?,
    })
}

pub(crate) fn load_tournament_row(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<TournamentRow, StoreError> {
    let sql = format!("SELECT {TOURNAMENT_COLUMNS} FROM tournaments WHERE id = ?1");
    tx.query_row(&sql, [tournament_id], tournament_row_from)
        .optional()?
        .ok_or(StoreError::NotFound { what: "tournament" })
}

pub(crate) fn load_participant_row(
    tx: &Transaction,
    tournament_id: &str,
    participant_id: &ParticipantId,
) -> Result<ParticipantRow, StoreError> {
    tx.query_row(
        "SELECT id, tournament_id, display_name, name_key, seed, status, entry_round, joined_at, dropped_at, anonymized_at
         FROM participants WHERE id = ?1 AND tournament_id = ?2",
        params![participant_id.as_str(), tournament_id],
        |row| {
            Ok(ParticipantRow {
                id: row.get(0)?,
                tournament_id: row.get(1)?,
                display_name: row.get(2)?,
                name_key: row.get(3)?,
                seed: row.get::<_, i64>(4)? as u32,
                status: row.get(5)?,
                entry_round: row.get::<_, i64>(6)? as u32,
                joined_at: row.get(7)?,
                dropped_at: row.get(8)?,
                anonymized_at: row.get(9)?,
            })
        },
    )
    .optional()?
    .ok_or(StoreError::NotFound {
        what: "participant",
    })
}

pub(crate) fn load_match_row(
    tx: &Transaction,
    tournament_id: &str,
    match_id: &str,
) -> Result<MatchRow, StoreError> {
    tx.query_row(
        "SELECT m.id, m.tournament_id, m.round_id, m.round_number, m.match_index, m.table_number,
                m.status, m.next_match_id, m.next_slot, m.winner_id, m.resolved_by, m.completed_at,
                r.status, r.stage
         FROM matches m JOIN rounds r ON r.id = m.round_id
         WHERE m.id = ?1 AND m.tournament_id = ?2",
        params![match_id, tournament_id],
        |row| {
            Ok(MatchRow {
                id: row.get(0)?,
                tournament_id: row.get(1)?,
                round_id: row.get(2)?,
                round_number: row.get::<_, i64>(3)? as u32,
                match_index: row.get::<_, i64>(4)? as u32,
                table_number: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                status: row.get(6)?,
                next_match_id: row.get(7)?,
                next_slot: row.get::<_, Option<i64>>(8)?.map(|v| v as u8),
                winner_id: row.get(9)?,
                resolved_by: row.get(10)?,
                completed_at: row.get(11)?,
                round_status: row.get(12)?,
                round_stage: row.get(13)?,
            })
        },
    )
    .optional()?
    .ok_or(StoreError::NotFound { what: "match" })
}

pub(crate) fn load_seats(
    tx: &Transaction,
    match_id: &str,
) -> Result<Vec<(u8, String)>, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT slot, participant_id FROM match_seats WHERE match_id = ?1 ORDER BY slot ASC",
    )?;
    let seats = stmt
        .query_map([match_id], |row| {
            Ok((row.get::<_, i64>(0)? as u8, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(seats)
}

fn load_participant_views(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<Vec<ParticipantView>, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT id, display_name, seed, status, entry_round, joined_at, dropped_at
         FROM participants WHERE tournament_id = ?1 ORDER BY seed ASC",
    )?;
    let rows = stmt
        .query_map([tournament_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? as u32,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)? as u32,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(id, display_name, seed, status, entry_round, joined_at, dropped_at)| {
                Ok(ParticipantView {
                    id,
                    display_name,
                    seed,
                    status: parse_participant_status(&status)?,
                    entry_round,
                    joined_at,
                    dropped_at,
                })
            },
        )
        .collect()
}

pub(crate) fn participant_view(row: &ParticipantRow) -> ParticipantView {
    ParticipantView {
        id: row.id.clone(),
        display_name: row.display_name.clone(),
        seed: row.seed,
        status: parse_participant_status(&row.status).unwrap_or(ParticipantStatus::Dropped),
        entry_round: row.entry_round,
        joined_at: row.joined_at,
        dropped_at: row.dropped_at,
    }
}

pub(crate) fn tournament_view(row: &TournamentRow) -> TournamentView {
    TournamentView {
        id: row.id.clone(),
        name: row.name.clone(),
        series_tag: row.series_tag.clone(),
        format: parse_format(&row.format).unwrap_or(Format::SwissTopCut),
        state: parse_state(&row.state).unwrap_or(TournamentStatus::Completed),
        registration_open: row.registration_open,
        round_count: row.round_count,
        top_cut_size: row.top_cut_size,
        current_round: row.current_round,
        max_participants: row.max_participants,
        revision: row.revision,
        created_at: row.created_at,
        started_at: row.started_at,
        completed_at: row.completed_at,
        credential_purged_at: row.credential_purged_at,
    }
}

fn summary_of(tx: &Transaction, row: &TournamentRow) -> Result<TournamentSummary, StoreError> {
    let participant_count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM participants WHERE tournament_id = ?1",
        [row.id.as_str()],
        |r| r.get(0),
    )?;
    Ok(TournamentSummary {
        id: row.id.clone(),
        name: row.name.clone(),
        series_tag: row.series_tag.clone(),
        format: parse_format(&row.format)?,
        state: parse_state(&row.state)?,
        registration_open: row.registration_open,
        round_count: row.round_count,
        top_cut_size: row.top_cut_size,
        current_round: row.current_round,
        participant_count: participant_count as u32,
        tables_count: row.tables_count,
        archived_at: row.archived_at,
        revision: row.revision,
        created_at: row.created_at,
        started_at: row.started_at,
        completed_at: row.completed_at,
        credential_purged_at: row.credential_purged_at,
        preset_id: row.preset_id.clone(),
        seed: row.seed,
    })
}

// ---------------------------------------------------------------------------
// Shared write helpers
// ---------------------------------------------------------------------------

/// Append one audit row (ids and non-secret counters only, never aliases,
/// tokens, hashes, IPs or user agents).
pub(crate) fn audit(
    tx: &Transaction,
    tournament_id: Option<&str>,
    now: i64,
    actor_type: &str,
    action: &str,
    target_kind: Option<&str>,
    target_id: Option<&str>,
    reason: Option<&str>,
    detail_json: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO audit_events
             (tournament_id, occurred_at, actor_type, action, target_kind, target_id, reason, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            tournament_id,
            now,
            actor_type,
            action,
            target_kind,
            target_id,
            reason,
            detail_json
        ],
    )?;
    Ok(())
}

pub(crate) fn bump_revision(
    tx: &Transaction,
    tournament_id: &str,
    now: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tournaments SET revision = revision + 1, updated_at = ?2 WHERE id = ?1",
        params![tournament_id, now],
    )?;
    Ok(())
}

/// Allocate the next monotonic "Anonymous Player #N" label from the shared
/// `anon_counter` setting ( Forget / Anonymize, C2). One allocation per forget.
pub(crate) fn next_anon_label(tx: &Transaction, now: i64) -> Result<String, StoreError> {
    let counter_raw: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'anon_counter'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let ordinal: i64 = counter_raw.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) + 1;
    tx.execute(
        "INSERT INTO app_settings (key, value, updated_at) VALUES ('anon_counter', ?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![ordinal.to_string(), now],
    )?;
    Ok(format!("Anonymous Player #{ordinal}"))
}

/// The shared conclusion path: COMPLETED + credential purge + audit, all inside
/// the caller's transaction. Never called twice per transaction.
pub(crate) fn conclude_in_tx(
    tx: &Transaction,
    tournament_id: &str,
    now: i64,
    action: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tournaments SET state = 'COMPLETED', completed_at = ?2, credential_purged_at = ?2,
                registration_open = 0, revision = revision + 1, updated_at = ?2
         WHERE id = ?1 AND state <> 'COMPLETED'",
        params![tournament_id, now],
    )?;
    let sessions = tx.execute(
        "DELETE FROM participant_sessions WHERE tournament_id = ?1",
        [tournament_id],
    )? as i64;
    let recovery = tx.execute(
        "DELETE FROM recovery_tokens WHERE tournament_id = ?1",
        [tournament_id],
    )? as i64;
    audit(
        tx,
        Some(tournament_id),
        now,
        "SYSTEM",
        action,
        Some("tournament"),
        Some(tournament_id),
        None,
        &json!({
            "sessions_deleted": sessions,
            "recovery_tokens_deleted": recovery,
        })
        .to_string(),
    )?;
    Ok(())
}

pub(crate) fn engine_for(format: Format) -> &'static dyn PairingEngine {
    match format {
        Format::SwissTopCut => &SwissTopCutEngine,
        Format::SingleElimination => &SingleEliminationEngine,
    }
}

pub(crate) fn format_config(row: &TournamentRow) -> FormatConfig {
    match row.format.as_str() {
        "SWISS_TOP_CUT" => FormatConfig::SwissTopCut {
            swiss_rounds: (row.round_count > 0).then_some(row.round_count),
            top_cut_size: row.top_cut_size,
        },
        _ => FormatConfig::SingleElimination,
    }
}

/// Build the deterministic engine input from committed rows: every entrant
/// (including REGISTERED/DROPPED), every round ordered by number, every match
/// ordered by match_index with ordered seats.
pub(crate) fn build_engine_context(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<EngineContext, StoreError> {
    let row = load_tournament_row(tx, tournament_id)?;
    let mut rounds: Vec<RoundRecord> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, number, stage, status FROM rounds WHERE tournament_id = ?1 ORDER BY number ASC",
        )?;
        let round_rows = stmt
            .query_map([tournament_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (round_id, number, stage, status) in round_rows {
            let mut matches: Vec<MatchRecord> = Vec::new();
            let mut mstmt = tx.prepare(
                "SELECT id, match_index, status, next_match_id, next_slot, winner_id
                 FROM matches WHERE round_id = ?1 ORDER BY match_index ASC",
            )?;
            let match_rows = mstmt
                .query_map([&round_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for (mid, index, status, next_id, next_slot, winner) in match_rows {
                let seats = load_seats(tx, &mid)?
                    .into_iter()
                    .map(|(slot, pid)| SeatPlan {
                        slot,
                        participant_id: ParticipantId::new(pid),
                    })
                    .collect();
                matches.push(MatchRecord {
                    id: MatchId::new(mid),
                    round_number: number as u32,
                    stage: parse_stage(&stage)?,
                    match_index: index as u32,
                    status: parse_match_status(&status)?,
                    seats,
                    winner_id: winner.map(ParticipantId::new),
                    next_match_id: next_id.map(MatchId::new),
                    next_slot: next_slot.map(|v| v as u8),
                });
            }
            rounds.push(RoundRecord {
                id: RoundId::new(round_id),
                number: number as u32,
                stage: parse_stage(&stage)?,
                status: parse_round_status(&status)?,
                matches,
            });
        }
    }
    let mut entrants: Vec<Entrant> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT id, seed, status, entry_round FROM participants WHERE tournament_id = ?1 ORDER BY seed ASC",
        )?;
        let rows = stmt
            .query_map([tournament_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (id, seed, status, entry_round) in rows {
            entrants.push(Entrant {
                participant_id: ParticipantId::new(id),
                seed: seed as u32,
                status: parse_participant_status(&status)?,
                entry_round: entry_round as u32,
                has_bye: false,
            });
        }
    }
    // Mirror the has_bye fact from the persisted BYE matches.
    let bye_holders: Vec<String> = rounds
        .iter()
        .flat_map(|r| r.matches.iter())
        .filter(|m| m.status == MatchStatus::Bye)
        .filter_map(|m| {
            m.seats
                .first()
                .map(|s| s.participant_id.as_str().to_string())
        })
        .collect();
    for entrant in &mut entrants {
        entrant.has_bye = bye_holders
            .iter()
            .any(|p| p == entrant.participant_id.as_str());
    }
    Ok(EngineContext {
        tournament_id: TournamentId::new(tournament_id.to_string()),
        seed: row.seed,
        status: parse_state(&row.state)?,
        round_count: row.round_count,
        top_cut_size: row.top_cut_size,
        current_round: row.current_round,
        entrants,
        rounds,
    })
}

/// Persist planned rounds. Plans may arrive final-round-first (elimination /
/// top-cut trees) or as one Swiss round; the first (lowest-number) round becomes
/// ACTIVE with its playable matches OPEN, later rounds stay SCHEDULED. Planned
/// BYEs become resolved BYE matches; tree links resolve against ids assigned
/// up-front so every next_match_id target exists before its feeder is inserted.
pub(crate) fn insert_planned_rounds(
    tx: &Transaction,
    tournament_id: &str,
    plans: &[RoundPlan],
    now: i64,
) -> Result<(), StoreError> {
    let mut ids: BTreeMap<(u32, u32), String> = BTreeMap::new();
    for plan in plans {
        for plan_match in &plan.matches {
            ids.insert((plan.round_number, plan_match.match_index), new_id());
        }
    }
    let first_number = plans
        .iter()
        .map(|p| p.round_number)
        .min()
        .ok_or_else(|| StoreError::CorruptData("empty round plan".into()))?;
    for plan in plans {
        let round_id = new_id();
        let round_status = if plan.round_number == first_number {
            "ACTIVE"
        } else {
            "SCHEDULED"
        };
        tx.execute(
            "INSERT INTO rounds (id, tournament_id, number, stage, status, forced_rematch, created_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)",
            params![
                round_id,
                tournament_id,
                plan.round_number as i64,
                stage_str(plan.stage),
                round_status,
                plan.forced_rematch as i64,
                now
            ],
        )?;
        for plan_match in &plan.matches {
            let mid = ids
                .get(&(plan.round_number, plan_match.match_index))
                .expect("match id assigned above")
                .clone();
            let next_id = plan_match
                .next_match
                .as_ref()
                .map(|n| ids[&(n.round_number, n.match_index)].clone());
            let (status, winner, resolved_by, completed_at) = match &plan_match.planned_bye {
                Some(bye) => ("BYE", Some(bye.winner_id.as_str()), Some("BYE"), Some(now)),
                None => {
                    if plan.round_number == first_number {
                        ("OPEN", None, None, None)
                    } else {
                        ("SCHEDULED", None, None, None)
                    }
                }
            };
            tx.execute(
                "INSERT INTO matches (id, tournament_id, round_id, round_number, match_index, table_number,
                                      status, next_match_id, next_slot, winner_id, resolved_by, completed_at,
                                      created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                params![
                    mid,
                    tournament_id,
                    round_id,
                    plan.round_number as i64,
                    plan_match.match_index as i64,
                    plan_match.table_number.map(|t| t as i64),
                    status,
                    next_id,
                    plan_match.next_match.as_ref().map(|n| n.slot as i64),
                    winner,
                    resolved_by,
                    completed_at,
                    now
                ],
            )?;
            for seat in &plan_match.seats {
                tx.execute(
                    "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        mid,
                        tournament_id,
                        seat.slot as i64,
                        seat.participant_id.as_str()
                    ],
                )?;
            }
        }
        if plan.forced_rematch {
            audit(
                tx,
                Some(tournament_id),
                now,
                "SYSTEM",
                "ROUND_FORCED_REMATCH",
                Some("round"),
                Some(round_id.as_str()),
                None,
                "{}",
            )?;
        }
    }
    Ok(())
}

/// Number of ACTIVE participants of a tournament (pairing eligibility).
pub(crate) fn active_participant_count(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<u32, StoreError> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM participants WHERE tournament_id = ?1 AND status = 'ACTIVE'",
        [tournament_id],
        |r| r.get(0),
    )?;
    Ok(count as u32)
}

/// Void every unresolved match (C3 ForcedVoid): PENDING_CONFIRM submissions are
/// deleted first (the immutability trigger allows exactly that delete); DISPUTED
/// submissions are immutable evidence and remain. Used by the forced conclusion
/// and by the fewer-than-two-active auto conclusion (B11).
fn void_unresolved_matches(
    tx: &Transaction,
    tournament_id: &str,
    now: i64,
) -> Result<(), StoreError> {
    let pending: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM matches WHERE tournament_id = ?1 AND status = 'PENDING_CONFIRM'",
        )?;
        stmt.query_map([tournament_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for match_id in &pending {
        tx.execute(
            "DELETE FROM result_submissions WHERE match_id = ?1",
            [match_id],
        )?;
    }
    tx.execute(
        "UPDATE matches SET status = 'VOIDED', updated_at = ?2
         WHERE tournament_id = ?1 AND status IN ('OPEN', 'PENDING_CONFIRM', 'DISPUTED')",
        params![tournament_id, now],
    )?;
    Ok(())
}

/// Outcome of walking a pre-wired elimination / top-cut tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TreeAdvance {
    /// A round became ACTIVE and has at least one match left to play.
    Activated,
    /// Nothing is left to play: the tournament concluded + purged in this transaction.
    Concluded,
}

/// Advance a winner into its pre-wired tree slot (the feeder's next match).
/// Refuses when the slot is already taken by someone else (corrupt tree).
fn advance_into_tree_slot(
    tx: &Transaction,
    tournament_id: &str,
    next_match_id: &Option<String>,
    next_slot: Option<u8>,
    winner: &str,
    now: i64,
) -> Result<(), StoreError> {
    let (Some(target), Some(slot)) = (next_match_id.as_deref(), next_slot) else {
        return Ok(());
    };
    let occupied: Option<String> = tx
        .query_row(
            "SELECT participant_id FROM match_seats WHERE match_id = ?1 AND slot = ?2",
            params![target, slot as i64],
            |row| row.get(0),
        )
        .optional()?;
    match occupied {
        None => {
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![target, tournament_id, slot as i64, winner],
            )?;
            tx.execute(
                "UPDATE matches SET updated_at = ?2 WHERE id = ?1",
                params![target, now],
            )?;
            Ok(())
        }
        Some(holder) if holder == winner => Ok(()),
        Some(_) => Err(StoreError::CorruptData(
            "advancement target seat already occupied".into(),
        )),
    }
}

/// B11: settle every SCHEDULED match of the round being activated against the
/// CURRENT participant statuses, before tables are numbered.
///
/// A participant dropped after they were advanced into a future round leaves a
/// seat nobody can play. Per match:
/// - two live seats -> OPEN (plays normally);
/// - one live seat + one DROPPED seat -> CONFIRMED for the live player with
///   `ADMIN_OVERRIDE` + a FORFEIT_AWARDED audit row, and the winner advances;
/// - one live seat whose other feeder was VOIDED (no opponent ever arrived) ->
///   a system BYE (one seat, winner = that seat, `resolved_by = 'BYE'`) and the
///   winner advances;
/// - zero live seats (both dropped / both feeders voided) -> VOIDED.
fn settle_dropped_seats(
    tx: &Transaction,
    tournament_id: &str,
    round_id: &str,
    now: i64,
) -> Result<(), StoreError> {
    let mut stmt = tx.prepare(
        "SELECT m.id, m.next_match_id, m.next_slot FROM matches m
         WHERE m.round_id = ?1 AND m.status = 'SCHEDULED'
         ORDER BY m.match_index ASC",
    )?;
    let scheduled: Vec<(String, Option<String>, Option<u8>)> = stmt
        .query_map([round_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for (mid, next_match_id, next_slot) in scheduled {
        let seats = load_seats(tx, &mid)?;
        let mut live: Vec<String> = Vec::new();
        let mut dropped: Vec<String> = Vec::new();
        for (_, pid) in &seats {
            let status: String = tx.query_row(
                "SELECT status FROM participants WHERE id = ?1",
                [pid.as_str()],
                |row| row.get(0),
            )?;
            if status == "DROPPED" {
                dropped.push(pid.clone());
            } else {
                live.push(pid.clone());
            }
        }
        if seats.len() == 2 && live.len() == 2 {
            tx.execute(
                "UPDATE matches SET status = 'OPEN', updated_at = ?2 WHERE id = ?1",
                params![mid, now],
            )?;
            continue;
        }
        if let [winner] = live.as_slice() {
            if dropped.is_empty() {
                // The opponent's feeder was voided: nothing to play, the live
                // player moves on through a system BYE.
                tx.execute(
                    "UPDATE matches SET status = 'BYE', winner_id = ?2, resolved_by = 'BYE',
                            table_number = NULL, completed_at = ?3, updated_at = ?3
                     WHERE id = ?1",
                    params![mid, winner, now],
                )?;
            } else {
                tx.execute(
                    "UPDATE matches SET status = 'CONFIRMED', winner_id = ?2,
                            resolved_by = 'ADMIN_OVERRIDE', completed_at = ?3, updated_at = ?3
                     WHERE id = ?1",
                    params![mid, winner, now],
                )?;
                audit(
                    tx,
                    Some(tournament_id),
                    now,
                    "ORGANIZER",
                    "FORFEIT_AWARDED",
                    Some("match"),
                    Some(mid.as_str()),
                    None,
                    &json!({
                        "winner_id": winner,
                        "dropped_participant_id": dropped[0],
                        "cause": "DROPPED_BEFORE_ROUND",
                    })
                    .to_string(),
                )?;
            }
            advance_into_tree_slot(tx, tournament_id, &next_match_id, next_slot, winner, now)?;
            continue;
        }
        tx.execute(
            "UPDATE matches SET status = 'VOIDED', updated_at = ?2 WHERE id = ?1",
            params![mid, now],
        )?;
    }
    Ok(())
}

/// Activate the next SCHEDULED round of a pre-wired elimination / top-cut tree:
/// dropped / voided seats are settled first (B11), then the remaining two-live-seat
/// matches become OPEN with tables 1..k in board order. When a round settles
/// completely on activation the walk continues into the next round; when no
/// round remains the tournament concludes + purges credentials in this same
/// transaction (TreeAdvance::Concluded).
fn advance_tree_rounds(
    tx: &Transaction,
    tournament_id: &str,
    now: i64,
) -> Result<TreeAdvance, StoreError> {
    loop {
        let next: Option<(String, i64)> = tx
            .query_row(
                "SELECT id, number FROM rounds WHERE tournament_id = ?1 AND status = 'SCHEDULED'
                 ORDER BY number ASC LIMIT 1",
                [tournament_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((round_id, number)) = next else {
            conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_AUTO_COMPLETED")?;
            return Ok(TreeAdvance::Concluded);
        };
        tx.execute(
            "UPDATE rounds SET status = 'ACTIVE' WHERE id = ?1",
            [&round_id],
        )?;
        settle_dropped_seats(tx, tournament_id, &round_id, now)?;
        let mut stmt = tx.prepare(
            "SELECT m.id FROM matches m
             WHERE m.round_id = ?1 AND m.status = 'OPEN'
             ORDER BY m.match_index ASC",
        )?;
        let match_ids = stmt
            .query_map([&round_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut table: i64 = 1;
        for mid in &match_ids {
            tx.execute(
                "UPDATE matches SET table_number = ?2, updated_at = ?3 WHERE id = ?1",
                params![mid, table, now],
            )?;
            table += 1;
        }
        tx.execute(
            "UPDATE tournaments SET current_round = ?2, updated_at = ?3 WHERE id = ?1",
            params![tournament_id, number, now],
        )?;
        let unresolved: i64 = tx.query_row(
            "SELECT COUNT(*) FROM matches WHERE round_id = ?1
             AND status NOT IN ('CONFIRMED', 'BYE', 'VOIDED')",
            [&round_id],
            |r| r.get(0),
        )?;
        if unresolved == 0 {
            // Every match of this round was already settled by the cascade: the
            // round is complete; keep walking the tree.
            tx.execute(
                "UPDATE rounds SET status = 'COMPLETED', completed_at = ?2 WHERE id = ?1",
                params![round_id, now],
            )?;
            continue;
        }
        return Ok(TreeAdvance::Activated);
    }
}

/// Mark the ACTIVE round COMPLETED when all of its matches are terminal, then
/// generate the next Swiss round / top-cut tree, activate the next pre-wired
/// tree round, or conclude + purge credentials. Returns true when the round
/// advanced (concluding counts as advancing).
fn advance_ready_round(
    tx: &Transaction,
    tournament_id: &str,
    row: &TournamentRow,
    now: i64,
) -> Result<bool, StoreError> {
    let active: Option<(String, i64, String)> = tx
        .query_row(
            "SELECT id, number, stage FROM rounds WHERE tournament_id = ?1 AND status = 'ACTIVE'
             ORDER BY number DESC LIMIT 1",
            [tournament_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((round_id, _number, stage)) = active else {
        return Ok(false);
    };
    let unresolved: i64 = tx.query_row(
        "SELECT COUNT(*) FROM matches WHERE round_id = ?1
         AND status NOT IN ('CONFIRMED', 'BYE', 'VOIDED')",
        [&round_id],
        |r| r.get(0),
    )?;
    if unresolved != 0 {
        return Ok(false);
    }
    tx.execute(
        "UPDATE rounds SET status = 'COMPLETED', completed_at = ?2 WHERE id = ?1 AND status = 'ACTIVE'",
        params![round_id, now],
    )?;
    match stage.as_str() {
        "SWISS" => {
            let ctx = build_engine_context(tx, tournament_id)?;
            let cfg = format_config(row);
            let engine = engine_for(parse_format(&row.format)?);
            match engine.plan_next(&ctx, &cfg)? {
                Some(plans) => {
                    let next_number = plans
                        .iter()
                        .map(|p| p.round_number)
                        .min()
                        .unwrap_or(ctx.current_round + 1);
                    insert_planned_rounds(tx, tournament_id, &plans, now)?;
                    tx.execute(
                        "UPDATE tournaments SET current_round = ?2, updated_at = ?3 WHERE id = ?1",
                        params![tournament_id, next_number as i64, now],
                    )?;
                }
                None => {
                    // Auto-complete (C5): no top cut, or fewer than two active entrants.
                    conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_AUTO_COMPLETED")?;
                }
            }
        }
        _ => {
            // Concluding counts as advancing (TreeAdvance::Concluded).
            advance_tree_rounds(tx, tournament_id, now)?;
        }
    }
    Ok(true)
}

/// Apply a confirmed result (dual confirm, admin override, forfeit): advance the
/// winner into its tree slot, complete the round, generate the next round /
/// top cut or activate the next tree round, and conclude + purge when the event
/// is finished. Returns true when the tournament concluded.
fn apply_confirm_effects(
    tx: &Transaction,
    tournament_id: &str,
    ctx: &EngineContext,
    cfg: &FormatConfig,
    engine: &dyn PairingEngine,
    outcome: &ConfirmedOutcome,
    now: i64,
) -> Result<bool, StoreError> {
    let effect = engine.validate_result(ctx, cfg, outcome)?;
    if let Some(advancement) = &effect.advancement {
        let occupied: i64 = tx.query_row(
            "SELECT COUNT(*) FROM match_seats WHERE match_id = ?1 AND slot = ?2",
            params![advancement.to_match_id.as_str(), advancement.to_slot as i64],
            |r| r.get(0),
        )?;
        if occupied != 0 {
            return Err(StoreError::Engine(EngineError::InvalidOutcome(
                "advancement target seat already occupied".into(),
            )));
        }
        tx.execute(
            "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                advancement.to_match_id.as_str(),
                tournament_id,
                advancement.to_slot as i64,
                advancement.winner_id.as_str()
            ],
        )?;
        tx.execute(
            "UPDATE matches SET updated_at = ?2 WHERE id = ?1",
            params![advancement.to_match_id.as_str(), now],
        )?;
    }
    if effect.round_complete {
        tx.execute(
            "UPDATE rounds SET status = 'COMPLETED', completed_at = ?3
             WHERE tournament_id = ?1 AND number = ?2",
            params![tournament_id, outcome.round_number as i64, now],
        )?;
    }
    if effect.tournament_complete {
        conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_AUTO_COMPLETED")?;
        return Ok(true);
    }
    if effect.round_complete {
        match outcome.stage {
            RoundStage::Swiss => {
                let post = build_engine_context(tx, tournament_id)?;
                match engine.plan_next(&post, cfg)? {
                    Some(plans) => {
                        let next_number = plans
                            .iter()
                            .map(|p| p.round_number)
                            .min()
                            .unwrap_or(post.current_round + 1);
                        insert_planned_rounds(tx, tournament_id, &plans, now)?;
                        tx.execute(
                            "UPDATE tournaments SET current_round = ?2, updated_at = ?3 WHERE id = ?1",
                            params![tournament_id, next_number as i64, now],
                        )?;
                    }
                    None => {
                        conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_AUTO_COMPLETED")?;
                        return Ok(true);
                    }
                }
            }
            RoundStage::TopCut | RoundStage::Elimination => {
                if advance_tree_rounds(tx, tournament_id, now)? == TreeAdvance::Concluded {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn claimed_winner_of(submitter: &str, outcome: &str, seats: &[(u8, String)]) -> String {
    if outcome == "WIN" {
        return submitter.to_string();
    }
    seats
        .iter()
        .find(|(_, p)| p != submitter)
        .map(|(_, p)| p.clone())
        .expect("a two-seat match always has an other seat")
}

fn seat_plans_of(seats: &[(u8, String)]) -> Vec<SeatPlan> {
    seats
        .iter()
        .map(|(slot, p)| SeatPlan {
            slot: *slot,
            participant_id: ParticipantId::new(p.clone()),
        })
        .collect()
}

fn confirmed_outcome_of(
    row: &MatchRow,
    seats: Vec<SeatPlan>,
    winner: ParticipantId,
    source: ResolvedBy,
) -> ConfirmedOutcome {
    ConfirmedOutcome {
        match_id: MatchId::new(row.id.clone()),
        round_number: row.round_number,
        stage: parse_stage(&row.round_stage).unwrap_or(RoundStage::Swiss),
        match_index: row.match_index,
        seats,
        winner_id: winner,
        source,
        next_match_id: row.next_match_id.clone().map(MatchId::new),
        next_slot: row.next_slot,
    }
}

/// The closed set of internal redeem-refusal reasons (C9 / B10). Exactly one of
/// these lands in `audit_events.detail_json` as `{ "reason": "..." }` - never the
/// code, never its hash - while the HTTP answer stays the same generic 410.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryRefusalReason {
    /// Not 32 base64url characters (no lookup happens at all).
    Malformed,
    /// No live token row for this hash (replayed, revoked or purged codes look like this).
    Unknown,
    /// The row still exists but its 300 s TTL elapsed.
    Expired,
    /// The row exists and was already redeemed.
    AlreadyRedeemed,
    /// The token's participant is no longer ACTIVE.
    ParticipantNotActive,
    /// The token's tournament is COMPLETED.
    TournamentNotInProgress,
    /// The single-use UPDATE changed no row (a concurrent redeem won).
    RaceLost,
}

impl RecoveryRefusalReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RecoveryRefusalReason::Malformed => "MALFORMED",
            RecoveryRefusalReason::Unknown => "UNKNOWN",
            RecoveryRefusalReason::Expired => "EXPIRED",
            RecoveryRefusalReason::AlreadyRedeemed => "ALREADY_REDEEMED",
            RecoveryRefusalReason::ParticipantNotActive => "PARTICIPANT_NOT_ACTIVE",
            RecoveryRefusalReason::TournamentNotInProgress => "TOURNAMENT_NOT_IN_PROGRESS",
            RecoveryRefusalReason::RaceLost => "RACE_LOST",
        }
    }
}

/// Record one RECOVERY_REDEEM_REFUSED row with the exact internal reason (B10)
/// and hand back the canonical generic error. `tournament_id` is the token's
/// tournament when a row was found, else None (global row).
fn refusal_error(
    tx: &Transaction,
    tournament_id: Option<&str>,
    participant_id: Option<&str>,
    now: i64,
    reason: RecoveryRefusalReason,
) -> StoreError {
    let _ = audit(
        tx,
        tournament_id,
        now,
        "SYSTEM",
        "RECOVERY_REDEEM_REFUSED",
        participant_id.map(|_| "participant"),
        participant_id,
        None,
        &json!({ "reason": reason.as_str() }).to_string(),
    );
    StoreError::RecoveryUnavailable
}

/// A recovery code is exactly 32 base64url characters (192-bit code, C13).
fn recovery_code_well_formed(raw: &str) -> bool {
    raw.len() == 32
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn iso_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| ms.to_string())
}

/// CSV formula-injection guard plus RFC 4180 quoting: any cell that a
/// spreadsheet could evaluate (leading = + - @ tab CR) gets a prefix quote.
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
                quoted.push('\"');
            } else {
                quoted.push(ch);
            }
        }
        quoted.push('"');
        quoted
    } else {
        guarded
    }
}

// ---------------------------------------------------------------------------
// Public API: tournament lifecycle
// ---------------------------------------------------------------------------

/// Explicit creation parameters; every field falls back to the referenced preset
/// when present, then to the defaults below.
#[derive(Clone, Debug, Default)]
pub struct CreateTournamentParams {
    pub name: String,
    pub series_tag: Option<String>,
    pub format: Option<Format>,
    /// Planned Swiss rounds (1..=12); None lets the engine choose at start.
    pub round_count: Option<u32>,
    /// None or 0 = no top cut, or 2 / 4 / 8.
    pub top_cut_size: Option<u32>,
    pub tables_count: Option<u32>,
    pub max_participants: Option<u32>,
    pub preset_id: Option<String>,
    pub pin_to_tv: bool,
}

#[derive(Clone, Debug)]
pub struct CreatePresetParams {
    pub name: String,
    pub format: Format,
    pub swiss_rounds: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub tables_count: Option<u32>,
    pub series_tag: Option<String>,
}

/// Returned by join_tournament: the raw 256-bit session token exists exactly
/// once, in this value; the caller sets it as the HttpOnly cookie immediately.
#[derive(Clone, Debug)]
pub struct JoinOutcome {
    pub participant: ParticipantView,
    pub session_token: String,
}

/// Credential row counts for one tournament (admin diagnostics / purge proof).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CredentialCounts {
    pub participant_sessions: u64,
    pub recovery_tokens: u64,
}

/// cancel-submit result (B5): the match status afterwards and whether the
/// caller's own pending vote was actually deleted. The transport publishes a
/// revision ONLY when `deleted` is true - an idempotent no-op must not produce
/// a spurious SSE revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CancelSubmitOutcome {
    pub status: MatchStatus,
    pub deleted: bool,
}

/// Result of the participant-level one-click Forget (B6): the anonymized
/// participant, its "Anonymous Player #N" label and every tournament whose
/// roster changed (the transport publishes a revision for each).
#[derive(Clone, Debug)]
pub struct ForgetParticipantOutcome {
    pub participant: ParticipantView,
    pub label: String,
    pub tournament_ids: Vec<String>,
}

/// What one retention sweep removed (B15, PG12 / PG13). All zero = nothing to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetentionSweepReport {
    pub expired_participant_sessions: u64,
    pub expired_recovery_tokens: u64,
    pub expired_admin_sessions: u64,
    pub regular_aliases_anonymized: u64,
    pub tournaments_deleted: u64,
}

impl RetentionSweepReport {
    /// True when any row was purged (the caller then truncates the WAL).
    pub fn anything_purged(&self) -> bool {
        self.expired_participant_sessions
            + self.expired_recovery_tokens
            + self.expired_admin_sessions
            + self.regular_aliases_anonymized
            + self.tournaments_deleted
            > 0
    }
}

/// Legal range for `tournament_retention_days` (B15 / spec "Retention").
pub const TOURNAMENT_RETENTION_DAYS_RANGE: (u32, u32) = (30, 3650);
pub const DEFAULT_TOURNAMENT_RETENTION_DAYS: u32 = 365;

impl Store {
    // -- creation, listing, cloning -----------------------------------------

    pub fn create_tournament(
        &self,
        p: CreateTournamentParams,
    ) -> Result<TournamentSummary, StoreError> {
        let name = validate_tournament_name(&p.name)?;
        let explicit_series = validate_series_tag(p.series_tag.as_deref())?;
        let explicit_tables = validate_tables_count(p.tables_count)?;
        let explicit_rounds = validate_swiss_rounds(p.round_count)?;
        let explicit_cut = validate_top_cut_size(p.top_cut_size.unwrap_or(0))?;
        let max_participants = p.max_participants.unwrap_or(64);
        if !(2..=256).contains(&max_participants) {
            return Err(StoreError::Validation {
                field: "max_participants",
                message: "max_participants must be between 2 and 256".into(),
            });
        }
        let explicit_format = p.format;
        let preset_id = p.preset_id.clone();
        let pin_to_tv = p.pin_to_tv;
        self.with_tx(move |tx| {
            let mut fmt = explicit_format;
            let mut series = explicit_series;
            let mut rounds = explicit_rounds;
            let mut cut = explicit_cut;
            let mut tables = explicit_tables;
            if let Some(pid) = preset_id.as_deref() {
                let preset: (
                    String,
                    Option<i64>,
                    Option<i64>,
                    Option<i64>,
                    Option<String>,
                ) = tx
                    .query_row(
                        "SELECT format, swiss_rounds, top_cut_size, tables_count, series_tag
                         FROM presets WHERE id = ?1",
                        [pid],
                        |row| {
                            Ok((
                                row.get(0)?,
                                row.get(1)?,
                                row.get(2)?,
                                row.get(3)?,
                                row.get(4)?,
                            ))
                        },
                    )
                    .optional()?
                    .ok_or(StoreError::NotFound { what: "preset" })?;
                fmt = fmt.or(parse_format(&preset.0).ok());
                rounds = rounds.or(preset.1.map(|v| v as u32));
                cut = cut.or(preset.2.map(|v| v as u32));
                tables = tables.or(preset.3.map(|v| v as u32));
                series = series.or(preset.4);
            }
            let format = fmt.unwrap_or(Format::SwissTopCut);
            if format == Format::SingleElimination {
                if rounds.is_some() || cut.is_some() {
                    return Err(StoreError::Validation {
                        field: "format",
                        message: "SINGLE_ELIMINATION takes no swiss_rounds or top_cut_size".into(),
                    });
                }
                rounds = None;
                cut = None;
            }
            let now = self.now_ms();
            let id = new_id();
            let seed = new_seed();
            tx.execute(
                "INSERT INTO tournaments (id, name, series_tag, format, state, registration_open,
                        round_count, top_cut_size, current_round, seed, max_participants,
                        tables_count, revision, preset_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'LOBBY', 1, ?5, ?6, 0, ?7, ?8, ?9, 0, ?10, ?11, ?11)",
                params![
                    id,
                    name,
                    series,
                    format_str(format),
                    rounds.unwrap_or(0) as i64,
                    cut.map(|v| v as i64),
                    seed as i64,
                    max_participants as i64,
                    tables.map(|v| v as i64),
                    preset_id,
                    now
                ],
            )?;
            audit(
                tx,
                Some(id.as_str()),
                now,
                "ORGANIZER",
                "TOURNAMENT_CREATED",
                Some("tournament"),
                Some(id.as_str()),
                None,
                &json!({
                    "format": format_str(format),
                    "preset_id": preset_id,
                })
                .to_string(),
            )?;
            if pin_to_tv {
                tx.execute(
                    "INSERT INTO app_settings (key, value, updated_at)
                         VALUES ('tv_pinned_tournament_id', ?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                         updated_at = excluded.updated_at",
                    params![id, now],
                )?;
                audit(
                    tx,
                    Some(id.as_str()),
                    now,
                    "ORGANIZER",
                    "TV_PINNED",
                    Some("tournament"),
                    Some(id.as_str()),
                    None,
                    "{}",
                )?;
            }
            let row = load_tournament_row(tx, &id)?;
            summary_of(tx, &row)
        })
    }

    pub fn list_tournaments(
        &self,
        series_tag: Option<&str>,
        status: Option<TournamentStatus>,
    ) -> Result<Vec<TournamentSummary>, StoreError> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(&format!(
                "SELECT {TOURNAMENT_COLUMNS} FROM tournaments ORDER BY created_at DESC, id DESC"
            ))?;
            let rows = stmt
                .query_map([], tournament_row_from)?
                .collect::<Result<Vec<_>, _>>()?;
            let mut out = Vec::new();
            for row in rows {
                if let Some(tag) = series_tag {
                    if row.series_tag.as_deref() != Some(tag) {
                        continue;
                    }
                }
                if let Some(state) = status {
                    if row.state != state_str(state) {
                        continue;
                    }
                }
                out.push(summary_of(tx, &row)?);
            }
            Ok(out)
        })
    }

    pub fn get_tournament(&self, tournament_id: &str) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }

    /// "Run Again": copy settings/format/tables_count/series_tag (and the preset
    /// link) into a fresh LOBBY tournament. The roster starts empty and zero
    /// credentials carry over - sessions and recovery tokens are never copied.
    pub fn clone_tournament(&self, source_id: &str) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let source = load_tournament_row(tx, source_id)?;
            let now = self.now_ms();
            let id = new_id();
            // The planned-rounds config only makes sense for Swiss; elimination
            // resolves its own round count at start.
            let round_count = if source.format == "SWISS_TOP_CUT" {
                source.round_count
            } else {
                0
            };
            tx.execute(
                "INSERT INTO tournaments (id, name, series_tag, format, state, registration_open,
                        round_count, top_cut_size, current_round, seed, max_participants,
                        tables_count, revision, preset_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'LOBBY', 1, ?5, ?6, 0, ?7, ?8, ?9, 0, ?10, ?11, ?11)",
                params![
                    id,
                    source.name,
                    source.series_tag,
                    source.format,
                    round_count as i64,
                    source.top_cut_size.map(|v| v as i64),
                    new_seed() as i64,
                    source.max_participants as i64,
                    source.tables_count.map(|v| v as i64),
                    source.preset_id,
                    now
                ],
            )?;
            audit(
                tx,
                Some(id.as_str()),
                now,
                "ORGANIZER",
                "RUN_AGAIN",
                Some("tournament"),
                Some(id.as_str()),
                None,
                &json!({ "source_tournament_id": source.id }).to_string(),
            )?;
            let row = load_tournament_row(tx, &id)?;
            summary_of(tx, &row)
        })
    }

    // -- TV pin + public listing --------------------------------------------

    pub fn pin_tv(&self, tournament_id: &str) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            // The existence check is mandatory: app_settings has no FK to tournaments.
            let row = load_tournament_row(tx, tournament_id)?;
            let now = self.now_ms();
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at)
                     VALUES ('tv_pinned_tournament_id', ?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                     updated_at = excluded.updated_at",
                params![tournament_id, now],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "TV_PINNED",
                Some("tournament"),
                Some(row.id.as_str()),
                None,
                "{}",
            )?;
            Ok(())
        })
    }

    pub fn unpin_tv(&self) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let now = self.now_ms();
            let previous: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = 'tv_pinned_tournament_id'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(previous) = previous {
                tx.execute(
                    "DELETE FROM app_settings WHERE key = 'tv_pinned_tournament_id'",
                    [],
                )?;
                audit(
                    tx,
                    None,
                    now,
                    "ORGANIZER",
                    "TV_UNPINNED",
                    Some("tournament"),
                    Some(previous.as_str()),
                    None,
                    "{}",
                )?;
            }
            Ok(())
        })
    }

    pub fn get_tv_pinned(&self) -> Result<Option<TournamentSummary>, StoreError> {
        self.with_tx(|tx| {
            let pinned: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = 'tv_pinned_tournament_id'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(tid) = pinned else {
                return Ok(None);
            };
            let row = load_tournament_row(tx, &tid)?;
            Ok(Some(summary_of(tx, &row)?))
        })
    }

    /// The public /api/joinable listing: LOBBY tournaments with open registration.
    pub fn get_public_active(&self) -> Result<PublicActiveResponse, StoreError> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT t.id, t.name, t.series_tag,
                        (SELECT COUNT(*) FROM participants p WHERE p.tournament_id = t.id)
                 FROM tournaments t
                 WHERE t.state = 'LOBBY' AND t.registration_open = 1
                 ORDER BY t.created_at ASC, t.id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)? as u32,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(PublicActiveResponse {
                events: rows
                    .into_iter()
                    .map(
                        |(id, name, series_tag, participant_count)| PublicActiveEvent {
                            id,
                            name,
                            series_tag,
                            state: TournamentStatus::Lobby,
                            registration_open: true,
                            participant_count,
                        },
                    )
                    .collect(),
            })
        })
    }

    // -- start / advance / conclude ------------------------------------------

    /// LOBBY -> IN_PROGRESS: every ACTIVE entrant plays (joined players are ACTIVE
    /// from the start, B1; any legacy REGISTERED row is upgraded here), the engine
    /// plans round 1 (Swiss) or the full tree final-first (single elimination), the
    /// seed is persisted, revision bumps and the start is audited.
    pub fn start_tournament(
        &self,
        tournament_id: &str,
        seed: Option<u64>,
    ) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let mut row = load_tournament_row(tx, tournament_id)?;
            if row.state != "LOBBY" {
                return Err(StoreError::InvalidState("tournament is not in LOBBY"));
            }
            let now = self.now_ms();
            // Backward compatibility only: rows written before B1 may still be
            // REGISTERED; every player is ACTIVE from join onward.
            tx.execute(
                "UPDATE participants SET status = 'ACTIVE'
                 WHERE tournament_id = ?1 AND status = 'REGISTERED'",
                [tournament_id],
            )?;
            let ctx = build_engine_context(tx, tournament_id)?;
            let active = ctx.active_count();
            if active < 2 {
                return Err(StoreError::InsufficientParticipants {
                    minimum: 2,
                    actual: active,
                });
            }
            let seed = seed.unwrap_or_else(new_seed);
            let format = parse_format(&row.format)?;
            let cfg = format_config(&row);
            let engine = engine_for(format);
            let resolved = engine.resolve(&cfg, active)?;
            let plan_ctx = EngineContext {
                tournament_id: ctx.tournament_id.clone(),
                seed,
                status: TournamentStatus::InProgress,
                round_count: resolved.round_count,
                top_cut_size: resolved.top_cut_size,
                current_round: 0,
                entrants: ctx.entrants.clone(),
                rounds: Vec::new(),
            };
            let plans = engine.plan_initial(&plan_ctx, &cfg)?;
            insert_planned_rounds(tx, tournament_id, &plans, now)?;
            tx.execute(
                "UPDATE tournaments SET state = 'IN_PROGRESS', registration_open = 0,
                        started_at = ?2, round_count = ?3, top_cut_size = ?4, current_round = 1,
                        seed = ?5, revision = revision + 1, updated_at = ?2
                 WHERE id = ?1 AND state = 'LOBBY'",
                params![
                    tournament_id,
                    now,
                    resolved.round_count as i64,
                    resolved.top_cut_size.map(|v| v as i64),
                    seed as i64
                ],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "TOURNAMENT_STARTED",
                Some("tournament"),
                Some(tournament_id),
                None,
                &json!({
                    "round_count": resolved.round_count,
                    "top_cut_size": resolved.top_cut_size,
                    "participants": active,
                })
                .to_string(),
            )?;
            row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }

    /// Attempt to advance when every match of the ACTIVE round is terminal.
    /// Returns whether an advancement happened (next round, top cut or conclusion).
    pub fn advance_if_ready(&self, tournament_id: &str) -> Result<bool, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Ok(false);
            }
            let now = self.now_ms();
            advance_ready_round(tx, tournament_id, &row, now)
        })
    }

    /// Advance the ACTIVE round now; refused while any match is unresolved.
    pub fn advance_round(&self, tournament_id: &str) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            let now = self.now_ms();
            let advanced = advance_ready_round(tx, tournament_id, &row, now)?;
            if !advanced {
                return Err(StoreError::RoundNotComplete);
            }
            bump_revision(tx, tournament_id, now)?;
            let row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }

    /// Organizer conclusion: COMPLETED + atomic hard DELETE of every participant
    /// session and recovery token in the same transaction, audited. Idempotent
    /// for an already-completed tournament.
    pub fn conclude_tournament(
        &self,
        tournament_id: &str,
    ) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return summary_of(tx, &row);
            }
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState(
                    "only an in-progress tournament can be concluded",
                ));
            }
            let now = self.now_ms();
            conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_CONCLUDED")?;
            let row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }
}

impl Store {
    // -- participant & session lifecycle -------------------------------------

    /// Join an open LOBBY tournament: validated display name, case-insensitive
    /// unique active name (partial unique index -> NAME_TAKEN), CSPRNG 256-bit
    /// session token stored only as SHA-256 hash with a 12 h expiry. The raw
    /// token is returned once for the HttpOnly cookie.
    ///
    /// B1 (spec-homebracket.md:279): participants join as `ACTIVE` immediately -
    /// never `REGISTERED` - so Start, Drop and the Recovery QR work on every
    /// joined player. `REGISTERED` survives only in the enum / SQL CHECK for
    /// backward compatibility with pre-existing rows.
    pub fn join_tournament(
        &self,
        tournament_id: &str,
        display_name: &str,
    ) -> Result<JoinOutcome, StoreError> {
        let validated = validate_display_name(display_name)?;
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "LOBBY" || !row.registration_open {
                return Err(StoreError::JoinClosed);
            }
            let now = self.now_ms();
            let live_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM participants
                 WHERE tournament_id = ?1 AND status IN ('REGISTERED', 'ACTIVE')",
                [tournament_id],
                |r| r.get(0),
            )?;
            if live_count as u32 >= row.max_participants {
                return Err(StoreError::TournamentFull);
            }
            let seed: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seed), 0) + 1 FROM participants WHERE tournament_id = ?1",
                [tournament_id],
                |r| r.get(0),
            )?;
            let id = new_id();
            let inserted = tx.execute(
                "INSERT INTO participants (id, tournament_id, display_name, name_key, seed, status, entry_round, joined_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ACTIVE', 1, ?6)",
                params![id, tournament_id, validated.display_name, validated.name_key, seed, now],
            );
            match inserted {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            let session_token = insert_participant_session(tx, tournament_id, &id, now)?;
            bump_revision(tx, tournament_id, now)?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "SYSTEM",
                "PARTICIPANT_ADDED",
                Some("participant"),
                Some(id.as_str()),
                None,
                "{}",
            )?;
            let row = load_participant_row(tx, tournament_id, &ParticipantId::new(id.clone()))?;
            Ok(JoinOutcome {
                participant: participant_view(&row),
                session_token,
            })
        })
    }

    /// Verify a participant session cookie token for one tournament: SHA-256
    /// hash lookup, tournament scope, non-revoked, non-expired and the
    /// tournament is not COMPLETED. Refreshes last_seen_at.
    pub fn resolve_participant_session(
        &self,
        tournament_id: &str,
        raw_token: &str,
    ) -> Result<ParticipantId, StoreError> {
        let hash = sha256_hex(raw_token.as_bytes());
        self.with_tx(|tx| {
            let now = self.now_ms();
            let found: Option<(i64, String)> = tx
                .query_row(
                    "SELECT s.id, s.participant_id FROM participant_sessions s
                     JOIN tournaments t ON t.id = s.tournament_id
                     WHERE s.tournament_id = ?1 AND s.token_hash = ?2
                       AND s.revoked_at IS NULL AND s.expires_at > ?3 AND t.state <> 'COMPLETED'",
                    params![tournament_id, hash, now],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((session_id, participant_id)) = found else {
                return Err(StoreError::SessionInvalid);
            };
            tx.execute(
                "UPDATE participant_sessions SET last_seen_at = ?2 WHERE id = ?1",
                params![session_id, now],
            )?;
            Ok(ParticipantId::new(participant_id))
        })
    }

    /// LEAVE (spec-homebracket.md:205, B12): ONLY the participant session cookie
    /// and its `participant_sessions` row (plus any unredeemed recovery tokens)
    /// are severed. The roster row is untouched in every state - `status` stays
    /// ACTIVE in LOBBY and IN_PROGRESS alike - so `tournaments.revision` does not
    /// bump, no audit row is written, and the organizer can still issue a Recovery
    /// QR to bring the player back.
    pub fn leave_tournament(
        &self,
        tournament_id: &str,
        caller: &ParticipantId,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            load_tournament_row(tx, tournament_id)?;
            tx.execute(
                "DELETE FROM participant_sessions WHERE participant_id = ?1 AND tournament_id = ?2",
                params![caller.as_str(), tournament_id],
            )?;
            tx.execute(
                "DELETE FROM recovery_tokens WHERE participant_id = ?1 AND tournament_id = ?2 AND redeemed_at IS NULL",
                params![caller.as_str(), tournament_id],
            )?;
            Ok(())
        })
    }

    /// The authoritative public snapshot (hb-core TournamentSnapshot): computed
    /// standings, rounds, matches with submission counts, my_submission for the
    /// cookie's own participant - and zero secret hashes anywhere.
    pub fn get_snapshot(
        &self,
        tournament_id: &str,
        me: Option<&ParticipantId>,
    ) -> Result<TournamentSnapshot, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            let now = self.now_ms();
            let participants = load_participant_views(tx, tournament_id)?;
            let mut stmt = tx.prepare(
                "SELECT id, number, stage, status, forced_rematch, created_at, completed_at
                 FROM rounds WHERE tournament_id = ?1 ORDER BY number ASC",
            )?;
            let round_rows = stmt
                .query_map([tournament_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut rounds: Vec<RoundView> = Vec::new();
            for (round_id, number, stage, status, forced, created_at, completed_at) in round_rows {
                let matches = load_match_views(tx, &round_id, number as u32, me)?;
                rounds.push(RoundView {
                    id: round_id,
                    number: number as u32,
                    stage: parse_stage(&stage)?,
                    status: parse_round_status(&status)?,
                    forced_rematch: forced != 0,
                    created_at,
                    completed_at,
                    matches,
                });
            }
            let ctx = build_engine_context(tx, tournament_id)?;
            let cfg = format_config(&row);
            let engine = engine_for(parse_format(&row.format)?);
            let names: HashMap<String, String> = participants
                .iter()
                .map(|p| (p.id.clone(), p.display_name.clone()))
                .collect();
            let standings = engine
                .standings(&ctx, &cfg)
                .iter()
                .map(|standing| {
                    StandingRow::from_standing(
                        standing,
                        names
                            .get(standing.participant_id.as_str())
                            .map(String::as_str)
                            .unwrap_or(""),
                    )
                })
                .collect();
            Ok(TournamentSnapshot {
                tournament: tournament_view(&row),
                participants,
                rounds,
                standings,
                server_time: now,
            })
        })
    }

    /// Credential row counts for one tournament (diagnostics / purge proof).
    pub fn credential_counts(&self, tournament_id: &str) -> Result<CredentialCounts, StoreError> {
        self.with_tx(|tx| credential_counts_of(tx, tournament_id))
    }

    // -- dual confirm / cancel submit ----------------------------------------

    /// One report vote by a seated participant. First vote -> PENDING_CONFIRM,
    /// agreeing second vote -> CONFIRMED + advancement + round completion (+ auto
    /// conclude + credential purge on the final), disagreement -> DISPUTED.
    /// A repeat vote by the same caller is refused (DUPLICATE_SUBMISSION).
    ///
    /// B14: `expected_revision` (the client's last seen `tournaments.revision`)
    /// is compared INSIDE this BEGIN IMMEDIATE transaction, so a concurrent
    /// mutation can never slip between the check and the write; a mismatch
    /// refuses with [StoreError::StaleRevision] (409 STALE_REVISION) and changes
    /// nothing.
    pub fn submit_match_result(
        &self,
        tournament_id: &str,
        match_id: &str,
        caller: &ParticipantId,
        winner_id: &ParticipantId,
        expected_revision: Option<u64>,
    ) -> Result<MatchStatus, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            if let Some(expected) = expected_revision {
                if expected != row.revision {
                    return Err(StoreError::StaleRevision { revision: row.revision });
                }
            }
            let now = self.now_ms();
            let m = load_match_row(tx, tournament_id, match_id)?;
            if m.round_status != "ACTIVE" {
                return Err(StoreError::MatchNotReportable);
            }
            if !matches!(
                parse_match_status(&m.status)?,
                MatchStatus::Open | MatchStatus::PendingConfirm
            ) {
                return Err(StoreError::MatchNotReportable);
            }
            let seats = load_seats(tx, match_id)?;
            if seats.len() != 2 {
                return Err(StoreError::MatchNotReportable);
            }
            if !seats.iter().any(|(_, p)| p == caller.as_str()) {
                return Err(StoreError::NotSeated);
            }
            if !seats.iter().any(|(_, p)| p == winner_id.as_str()) {
                return Err(StoreError::WinnerNotSeated);
            }
            let duplicate: Option<String> = tx
                .query_row(
                    "SELECT outcome FROM result_submissions WHERE match_id = ?1 AND participant_id = ?2",
                    params![match_id, caller.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            if duplicate.is_some() {
                return Err(StoreError::DuplicateSubmission);
            }
            let outcome_text = if winner_id.as_str() == caller.as_str() {
                "WIN"
            } else {
                "LOSS"
            };
            tx.execute(
                "INSERT INTO result_submissions (match_id, tournament_id, participant_id, outcome, submitted_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![match_id, tournament_id, caller.as_str(), outcome_text, now],
            )?;
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM result_submissions WHERE match_id = ?1",
                [match_id],
                |r| r.get(0),
            )?;
            if count == 1 {
                let changed = tx.execute(
                    "UPDATE matches SET status = 'PENDING_CONFIRM', updated_at = ?2
                     WHERE id = ?1 AND status IN ('OPEN', 'PENDING_CONFIRM')",
                    params![match_id, now],
                )?;
                if changed != 1 {
                    return Err(StoreError::MatchNotReportable);
                }
                bump_revision(tx, tournament_id, now)?;
                return Ok(MatchStatus::PendingConfirm);
            }
            // Two votes: derive both claimed winners from the immutable submissions.
            let mut stmt = tx.prepare(
                "SELECT participant_id, outcome FROM result_submissions WHERE match_id = ?1 ORDER BY id ASC",
            )?;
            let votes = stmt
                .query_map([match_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut claimed: Vec<String> = Vec::new();
            for (submitter, outcome) in &votes {
                claimed.push(claimed_winner_of(submitter, outcome, &seats));
            }
            if claimed.len() == 2 && claimed[0] == claimed[1] {
                let winner = ParticipantId::new(claimed[0].clone());
                // Build the engine context BEFORE the match becomes terminal:
                // validate_result refuses already-resolved matches (C3).
                let ctx = build_engine_context(tx, tournament_id)?;
                let cfg = format_config(&row);
                let engine = engine_for(parse_format(&row.format)?);
                let outcome = confirmed_outcome_of(
                    &m,
                    seat_plans_of(&seats),
                    winner.clone(),
                    ResolvedBy::DualConfirm,
                );
                tx.execute(
                    "UPDATE matches SET status = 'CONFIRMED', winner_id = ?2, resolved_by = 'DUAL_CONFIRM',
                            completed_at = ?3, updated_at = ?3
                     WHERE id = ?1 AND status = 'PENDING_CONFIRM'",
                    params![match_id, winner.as_str(), now],
                )?;
                let concluded =
                    apply_confirm_effects(tx, tournament_id, &ctx, &cfg, engine, &outcome, now)?;
                if !concluded {
                    bump_revision(tx, tournament_id, now)?;
                }
                Ok(MatchStatus::Confirmed)
            } else {
                tx.execute(
                    "UPDATE matches SET status = 'DISPUTED', updated_at = ?2
                     WHERE id = ?1 AND status = 'PENDING_CONFIRM'",
                    params![match_id, now],
                )?;
                bump_revision(tx, tournament_id, now)?;
                Ok(MatchStatus::Disputed)
            }
        })
    }

    /// cancel-submit (C3 contract, spec-homebracket.md:119-130). Guards IN ORDER:
    /// tournament in progress (409 INVALID_STATE) -> match in this tournament
    /// (404) -> **caller seated** (403 NOT_SEATED, B5: checked BEFORE the match
    /// status so an unseated caller can never learn the match state) -> status.
    ///
    /// PENDING_CONFIRM + the caller holds the pending vote: that one row is
    /// deleted, the match returns to OPEN, revision +1. PENDING_CONFIRM + no
    /// vote of the caller's: idempotent 200, no write. Any other status: 409
    /// MATCH_NOT_REPORTABLE (DISPUTED / CONFIRMED / BYE / VOIDED are immutable,
    /// OPEN has nothing to cancel). No audit row (participant action).
    pub fn cancel_match_submission(
        &self,
        tournament_id: &str,
        match_id: &str,
        caller: &ParticipantId,
    ) -> Result<CancelSubmitOutcome, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            let m = load_match_row(tx, tournament_id, match_id)?;
            let seats = load_seats(tx, match_id)?;
            if !seats.iter().any(|(_, p)| p == caller.as_str()) {
                return Err(StoreError::NotSeated);
            }
            if m.round_status != "ACTIVE" || m.status != "PENDING_CONFIRM" {
                return Err(StoreError::MatchNotReportable);
            }
            let now = self.now_ms();
            let deleted = tx.execute(
                "DELETE FROM result_submissions WHERE match_id = ?1 AND participant_id = ?2",
                params![match_id, caller.as_str()],
            )?;
            if deleted > 0 {
                tx.execute(
                    "UPDATE matches SET status = 'OPEN', updated_at = ?2
                     WHERE id = ?1 AND status = 'PENDING_CONFIRM'",
                    params![match_id, now],
                )?;
                bump_revision(tx, tournament_id, now)?;
            }
            Ok(CancelSubmitOutcome {
                status: MatchStatus::Open,
                deleted: deleted > 0,
            })
        })
    }

    // -- single-use recovery QR -----------------------------------------------

    /// Mint a single-use 5-minute recovery code for one participant; any prior
    /// unredeemed code is revoked first and the issue is audited. The raw code
    /// exists exactly once (QR URL).
    pub fn mint_recovery_token(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<String, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return Err(StoreError::InvalidState("tournament is completed"));
            }
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            if participant.status == "DROPPED" {
                return Err(StoreError::InvalidState("participant is dropped"));
            }
            let now = self.now_ms();
            mint_recovery_token_tx(tx, tournament_id, participant_id.as_str(), now)
        })
    }

    /// Redeem a recovery code in ONE atomic transaction: hash lookup, TTL and
    /// single-use guard (UPDATE ... WHERE redeemed_at IS NULL must change exactly
    /// 1 row), revocation of all prior sessions, fresh 12 h session minted.
    /// Every refusal logs RECOVERY_REDEEM_REFUSED with the exact internal reason
    /// (B10) and returns the same generic RecoveryUnavailable.
    pub fn redeem_recovery_token(
        &self,
        raw_code: &str,
    ) -> Result<(String, ParticipantId, String), StoreError> {
        let trimmed = raw_code.trim();
        if !recovery_code_well_formed(trimmed) {
            // MALFORMED: no lookup, no hash of the code anywhere; one global row.
            // The audit row must SURVIVE, so the refusal leaves the transaction
            // as a committed value (with_tx only commits an Ok).
            let refusal = self.with_tx(|tx| {
                Ok(refusal_error(
                    tx,
                    None,
                    None,
                    self.now_ms(),
                    RecoveryRefusalReason::Malformed,
                ))
            })?;
            return Err(refusal);
        }
        let hash = sha256_hex(trimmed.as_bytes());
        // Refusal audits must survive the transaction: the inner closure returns
        // the refusal as a committed value instead of an error, so only real
        // failures (SQL) roll the transaction back.
        let committed = self.with_tx(|tx| {
            let now = self.now_ms();
            let attempt: Result<(String, ParticipantId, String), StoreError> = (|| {
                let found: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT id, participant_id, tournament_id FROM recovery_tokens
                         WHERE token_hash = ?1 AND redeemed_at IS NULL AND expires_at > ?2",
                        params![hash, now],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((token_id, participant_id, tournament_id)) = found else {
                    // No live row. If the hash still maps to a stored row the
                    // refusal is attributed to that row with the precise reason
                    // (EXPIRED / ALREADY_REDEEMED); redeemed rows are normally
                    // hard-deleted, so a replayed, revoked or purged code is UNKNOWN.
                    let stale: Option<(String, String, Option<i64>, i64)> = tx
                        .query_row(
                            "SELECT participant_id, tournament_id, redeemed_at, expires_at
                             FROM recovery_tokens WHERE token_hash = ?1 LIMIT 1",
                            params![hash],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                        )
                        .optional()?;
                    return Err(match stale {
                        Some((pid, tid, redeemed_at, expires_at)) => {
                            let reason = if redeemed_at.is_some() {
                                RecoveryRefusalReason::AlreadyRedeemed
                            } else if expires_at <= now {
                                RecoveryRefusalReason::Expired
                            } else {
                                RecoveryRefusalReason::Unknown
                            };
                            refusal_error(tx, Some(tid.as_str()), Some(pid.as_str()), now, reason)
                        }
                        None => refusal_error(tx, None, None, now, RecoveryRefusalReason::Unknown),
                    });
                };
                let participant = load_participant_row(
                    tx,
                    &tournament_id,
                    &ParticipantId::new(participant_id.clone()),
                )?;
                let tournament = load_tournament_row(tx, &tournament_id)?;
                if participant.status != "ACTIVE" {
                    return Err(refusal_error(
                        tx,
                        Some(tournament_id.as_str()),
                        Some(participant_id.as_str()),
                        now,
                        RecoveryRefusalReason::ParticipantNotActive,
                    ));
                }
                if tournament.state == "COMPLETED" {
                    return Err(refusal_error(
                        tx,
                        Some(tournament_id.as_str()),
                        Some(participant_id.as_str()),
                        now,
                        RecoveryRefusalReason::TournamentNotInProgress,
                    ));
                }
                // The single-use race guard: only the transaction that flips
                // redeemed_at from NULL wins; every other concurrent redeem loses.
                let changed = tx.execute(
                    "UPDATE recovery_tokens SET redeemed_at = ?2 WHERE id = ?1 AND redeemed_at IS NULL",
                    params![token_id, now],
                )?;
                if changed != 1 {
                    return Err(refusal_error(
                        tx,
                        Some(tournament_id.as_str()),
                        Some(participant_id.as_str()),
                        now,
                        RecoveryRefusalReason::RaceLost,
                    ));
                }
                // Revoke every existing session + all recovery rows for the participant.
                tx.execute(
                    "DELETE FROM participant_sessions WHERE participant_id = ?1 AND tournament_id = ?2",
                    params![participant_id.as_str(), tournament_id.as_str()],
                )?;
                tx.execute(
                    "DELETE FROM recovery_tokens WHERE participant_id = ?1 AND tournament_id = ?2",
                    params![participant_id.as_str(), tournament_id.as_str()],
                )?;
                let raw_session =
                    insert_participant_session(tx, &tournament_id, &participant_id, now)?;
                audit(
                    tx,
                    Some(tournament_id.as_str()),
                    now,
                    "SYSTEM",
                    "RECOVERY_REDEEMED",
                    Some("participant"),
                    Some(participant_id.as_str()),
                    None,
                    "{}",
                )?;
                Ok((tournament_id, ParticipantId::new(participant_id), raw_session))
            })();
            // Refusals commit together with their audit rows; every other
            // failure rolls the whole transaction back.
            match attempt {
                Ok(value) => Ok(Ok(value)),
                Err(StoreError::RecoveryUnavailable) => Ok(Err(StoreError::RecoveryUnavailable)),
                Err(other) => Err(other),
            }
        });
        committed?
    }
}

fn credential_counts_of(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<CredentialCounts, StoreError> {
    let sessions: i64 = tx.query_row(
        "SELECT COUNT(*) FROM participant_sessions WHERE tournament_id = ?1",
        [tournament_id],
        |r| r.get(0),
    )?;
    let recovery: i64 = tx.query_row(
        "SELECT COUNT(*) FROM recovery_tokens WHERE tournament_id = ?1",
        [tournament_id],
        |r| r.get(0),
    )?;
    Ok(CredentialCounts {
        participant_sessions: sessions as u64,
        recovery_tokens: recovery as u64,
    })
}

fn load_match_views(
    tx: &Transaction,
    round_id: &str,
    round_number: u32,
    me: Option<&ParticipantId>,
) -> Result<Vec<MatchView>, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT id, match_index, table_number, status, next_match_id, next_slot, winner_id, resolved_by, completed_at
         FROM matches WHERE round_id = ?1 ORDER BY match_index ASC",
    )?;
    let rows = stmt
        .query_map([round_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<i64>>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut views = Vec::new();
    for (mid, index, table_number, status, next_id, next_slot, winner, resolved_by, completed_at) in
        rows
    {
        let seats = load_seats(tx, &mid)?
            .into_iter()
            .map(|(slot, pid)| MatchSeatView {
                slot,
                participant_id: pid,
            })
            .collect();
        let submission_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM result_submissions WHERE match_id = ?1",
            [&mid],
            |r| r.get(0),
        )?;
        let my_submission = match me {
            Some(me) => match vote_outcome_of(tx, &mid, me)? {
                Some((outcome, submitted_at)) => Some(SubmissionView {
                    participant_id: me.as_str().to_string(),
                    outcome: parse_outcome_str(&outcome)?,
                    submitted_at,
                }),
                None => None,
            },
            None => None,
        };
        views.push(MatchView {
            id: mid,
            round_id: round_id.to_string(),
            round_number,
            match_index: index as u32,
            table_number: table_number.map(|v| v as u32),
            status: parse_match_status(&status)?,
            seats,
            next_match_id: next_id,
            next_slot: next_slot.map(|v| v as u8),
            winner_id: winner,
            resolved_by: resolved_by.map(|v| parse_resolved_by(&v)).transpose()?,
            completed_at,
            submission_count: submission_count as u32,
            my_submission,
        });
    }
    Ok(views)
}

impl Store {
    // -- live organizer ops ---------------------------------------------------

    /// Organizer resolve: OPEN / PENDING_CONFIRM / DISPUTED -> CONFIRMED with
    /// ADMIN_OVERRIDE + required reason, then the shared advancement/round/
    /// conclusion path (final match concludes + purges credentials).
    ///
    /// B14: `expected_revision` is checked INSIDE the transaction (409
    /// STALE_REVISION on mismatch, nothing written).
    pub fn override_match_result(
        &self,
        tournament_id: &str,
        match_id: &str,
        winner_id: &ParticipantId,
        reason: &str,
        expected_revision: Option<u64>,
    ) -> Result<MatchStatus, StoreError> {
        let reason = validate_reason(reason)?;
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            if let Some(expected) = expected_revision {
                if expected != row.revision {
                    return Err(StoreError::StaleRevision { revision: row.revision });
                }
            }
            let m = load_match_row(tx, tournament_id, match_id)?;
            if m.round_status != "ACTIVE" {
                return Err(StoreError::MatchNotReportable);
            }
            if !matches!(
                parse_match_status(&m.status)?,
                MatchStatus::Open | MatchStatus::PendingConfirm | MatchStatus::Disputed
            ) {
                return Err(StoreError::MatchNotReportable);
            }
            let seats = load_seats(tx, match_id)?;
            if !seats.iter().any(|(_, p)| p == winner_id.as_str()) {
                return Err(StoreError::WinnerNotSeated);
            }
            let now = self.now_ms();
            let ctx = build_engine_context(tx, tournament_id)?;
            let cfg = format_config(&row);
            let engine = engine_for(parse_format(&row.format)?);
            let outcome = confirmed_outcome_of(
                &m,
                seat_plans_of(&seats),
                winner_id.clone(),
                ResolvedBy::AdminOverride,
            );
            let submission_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM result_submissions WHERE match_id = ?1",
                [match_id],
                |r| r.get(0),
            )?;
            let previous_status = m.status.clone();
            tx.execute(
                "UPDATE matches SET status = 'CONFIRMED', winner_id = ?2, resolved_by = 'ADMIN_OVERRIDE',
                        completed_at = ?3, updated_at = ?3
                 WHERE id = ?1",
                params![match_id, winner_id.as_str(), now],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "MATCH_OVERRIDE",
                Some("match"),
                Some(match_id),
                Some(reason.as_str()),
                &json!({
                    "winner_id": winner_id.as_str(),
                    "previous_status": previous_status,
                    "submission_count": submission_count,
                })
                .to_string(),
            )?;
            let concluded =
                apply_confirm_effects(tx, tournament_id, &ctx, &cfg, engine, &outcome, now)?;
            if !concluded {
                bump_revision(tx, tournament_id, now)?;
            }
            Ok(MatchStatus::Confirmed)
        })
    }

    /// Drop a participant: marks DROPPED, hard-deletes their credentials, and
    /// when they sit in an unresolved match of the ACTIVE round awards the
    /// opponent a forfeit (CONFIRMED + ADMIN_OVERRIDE + FORFEIT_AWARDED audit)
    /// including the shared round-completion / conclusion path.
    pub fn drop_participant(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<ParticipantView, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return Err(StoreError::InvalidState("tournament is completed"));
            }
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            if participant.status == "DROPPED" {
                return Err(StoreError::InvalidState("participant is already dropped"));
            }
            let now = self.now_ms();
            tx.execute(
                "UPDATE participants SET status = 'DROPPED', dropped_at = ?3
                 WHERE id = ?1 AND tournament_id = ?2 AND status <> 'DROPPED'",
                params![participant_id.as_str(), tournament_id, now],
            )?;
            tx.execute(
                "DELETE FROM participant_sessions WHERE participant_id = ?1 AND tournament_id = ?2",
                params![participant_id.as_str(), tournament_id],
            )?;
            tx.execute(
                "DELETE FROM recovery_tokens WHERE participant_id = ?1 AND tournament_id = ?2",
                params![participant_id.as_str(), tournament_id],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "PARTICIPANT_DROPPED",
                Some("participant"),
                Some(participant_id.as_str()),
                None,
                "{}",
            )?;
            // Forfeit when seated unresolved in the current ACTIVE round.
            let seated: Option<String> = tx
                .query_row(
                    "SELECT m.id FROM match_seats ms
                     JOIN matches m ON m.id = ms.match_id
                     JOIN rounds r ON r.id = m.round_id
                     WHERE ms.participant_id = ?1 AND ms.tournament_id = ?2
                       AND r.status = 'ACTIVE'
                       AND m.status IN ('OPEN', 'PENDING_CONFIRM', 'DISPUTED')
                     LIMIT 1",
                    params![participant_id.as_str(), tournament_id],
                    |r| r.get(0),
                )
                .optional()?;
            let mut concluded = false;
            if let Some(mid) = seated {
                let m = load_match_row(tx, tournament_id, &mid)?;
                let seats = load_seats(tx, &mid)?;
                let opponent = seats
                    .iter()
                    .find(|(_, p)| p != participant_id.as_str())
                    .map(|(_, p)| p.clone())
                    .ok_or(StoreError::CorruptData("forfeit match has no opponent".into()))?;
                let ctx = build_engine_context(tx, tournament_id)?;
                let cfg = format_config(&row);
                let engine = engine_for(parse_format(&row.format)?);
                let outcome = confirmed_outcome_of(
                    &m,
                    seat_plans_of(&seats),
                    ParticipantId::new(opponent.clone()),
                    ResolvedBy::AdminOverride,
                );
                tx.execute(
                    "UPDATE matches SET status = 'CONFIRMED', winner_id = ?2, resolved_by = 'ADMIN_OVERRIDE',
                            completed_at = ?3, updated_at = ?3
                     WHERE id = ?1",
                    params![mid, opponent.as_str(), now],
                )?;
                audit(
                    tx,
                    Some(tournament_id),
                    now,
                    "ORGANIZER",
                    "FORFEIT_AWARDED",
                    Some("match"),
                    Some(mid.as_str()),
                    None,
                    &json!({
                        "winner_id": opponent,
                        "dropped_participant_id": participant_id.as_str(),
                    })
                    .to_string(),
                )?;
                concluded =
                    apply_confirm_effects(tx, tournament_id, &ctx, &cfg, engine, &outcome, now)?;
            }
            // B11: fewer than two ACTIVE participants can no longer produce a
            // playable match. The last player standing is the champion
            // (hb-core::standings), every unresolved match is voided and the event
            // concludes + purges credentials in this same transaction.
            if !concluded && row.state == "IN_PROGRESS" && active_participant_count(tx, tournament_id)? < 2 {
                void_unresolved_matches(tx, tournament_id, now)?;
                conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_AUTO_COMPLETED")?;
                concluded = true;
            }
            if !concluded {
                bump_revision(tx, tournament_id, now)?;
            }
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            Ok(participant_view(&participant))
        })
    }

    /// Re-enter a dropped participant: ACTIVE again with entry_round = current
    /// round + 1 (1 back in LOBBY). Only while Swiss rounds are being played.
    pub fn reenter_participant(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<ParticipantView, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return Err(StoreError::InvalidState("tournament is completed"));
            }
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            if participant.status != "DROPPED" {
                return Err(StoreError::InvalidState("participant is not dropped"));
            }
            let entry_round: u32 = match row.state.as_str() {
                "LOBBY" => 1,
                _ => {
                    let stage: Option<String> = tx
                        .query_row(
                            "SELECT stage FROM rounds WHERE tournament_id = ?1 AND status = 'ACTIVE'
                             ORDER BY number DESC LIMIT 1",
                            [tournament_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(stage) = stage {
                        if parse_stage(&stage)? != RoundStage::Swiss {
                            return Err(StoreError::ReentryNotAllowed);
                        }
                    }
                    row.current_round + 1
                }
            };
            let now = self.now_ms();
            let updated = tx.execute(
                "UPDATE participants SET status = 'ACTIVE', dropped_at = NULL, entry_round = ?3
                 WHERE id = ?1 AND tournament_id = ?2 AND status = 'DROPPED'",
                params![participant_id.as_str(), tournament_id, entry_round as i64],
            );
            match updated {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "PARTICIPANT_REENTERED",
                Some("participant"),
                Some(participant_id.as_str()),
                None,
                "{}",
            )?;
            bump_revision(tx, tournament_id, now)?;
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            Ok(participant_view(&participant))
        })
    }

    /// Late join while Swiss rounds are being played (or in LOBBY): inserts the
    /// ACTIVE participant at entry_round = current round + 1 and mints a 5-minute
    /// single-use pass QR code so the player can bind their phone.
    pub fn late_join_participant(
        &self,
        tournament_id: &str,
        display_name: &str,
    ) -> Result<(ParticipantView, String), StoreError> {
        let validated = validate_display_name(display_name)?;
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return Err(StoreError::InvalidState("tournament is completed"));
            }
            if row.state == "IN_PROGRESS" {
                let stage: Option<String> = tx
                    .query_row(
                        "SELECT stage FROM rounds WHERE tournament_id = ?1 AND status = 'ACTIVE'
                         ORDER BY number DESC LIMIT 1",
                        [tournament_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(stage) = stage {
                    if parse_stage(&stage)? != RoundStage::Swiss {
                        return Err(StoreError::InvalidState(
                            "late join is only possible during Swiss rounds",
                        ));
                    }
                }
            }
            let now = self.now_ms();
            let live_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM participants
                 WHERE tournament_id = ?1 AND status IN ('REGISTERED', 'ACTIVE')",
                [tournament_id],
                |r| r.get(0),
            )?;
            if live_count as u32 >= row.max_participants {
                return Err(StoreError::TournamentFull);
            }
            let seed: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seed), 0) + 1 FROM participants WHERE tournament_id = ?1",
                [tournament_id],
                |r| r.get(0),
            )?;
            let id = new_id();
            let entry_round = row.current_round + 1;
            let inserted = tx.execute(
                "INSERT INTO participants (id, tournament_id, display_name, name_key, seed, status, entry_round, joined_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ACTIVE', ?6, ?7)",
                params![
                    id,
                    tournament_id,
                    validated.display_name,
                    validated.name_key,
                    seed,
                    entry_round as i64,
                    now
                ],
            );
            match inserted {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "PARTICIPANT_ADDED",
                Some("participant"),
                Some(id.as_str()),
                None,
                &json!({ "late": true, "entry_round": entry_round }).to_string(),
            )?;
            let code = mint_recovery_token_tx(tx, tournament_id, id.as_str(), now)?;
            bump_revision(tx, tournament_id, now)?;
            let participant = load_participant_row(tx, tournament_id, &ParticipantId::new(id))?;
            Ok((participant_view(&participant), code))
        })
    }

    /// Rename: validated display name + case-insensitive uniqueness, display
    /// name and name_key updated together; anonymized participants stay renamed
    /// away forever (erasure irreversibility).
    pub fn rename_participant(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
        new_name: &str,
    ) -> Result<ParticipantView, StoreError> {
        let validated = validate_display_name(new_name)?;
        self.with_tx(|tx| {
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            if participant.anonymized_at.is_some() {
                return Err(StoreError::InvalidState(
                    "an anonymized participant cannot be renamed",
                ));
            }
            let now = self.now_ms();
            let updated = tx.execute(
                "UPDATE participants SET display_name = ?3, name_key = ?4
                 WHERE id = ?1 AND tournament_id = ?2",
                params![
                    participant_id.as_str(),
                    tournament_id,
                    validated.display_name,
                    validated.name_key
                ],
            );
            match updated {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "PARTICIPANT_RENAMED",
                Some("participant"),
                Some(participant_id.as_str()),
                None,
                "{}",
            )?;
            bump_revision(tx, tournament_id, now)?;
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            Ok(participant_view(&participant))
        })
    }

    /// Swap two seated participants (within one match or across matches of the
    /// same round). Only the current ACTIVE round, OPEN matches with zero
    /// submissions are swappable; seats are deleted then re-inserted so the
    /// one-seat-per-round triggers never see a duplicate.
    pub fn swap_seats(
        &self,
        tournament_id: &str,
        seat_a: (&MatchId, u8),
        seat_b: (&MatchId, u8),
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            let (match_a, slot_a) = seat_a;
            let (match_b, slot_b) = seat_b;
            let ma = load_match_row(tx, tournament_id, match_a.as_str())?;
            let mb = load_match_row(tx, tournament_id, match_b.as_str())?;
            if ma.round_id != mb.round_id || ma.round_status != "ACTIVE" {
                return Err(StoreError::MatchNotSwappable);
            }
            if ma.status != "OPEN" || mb.status != "OPEN" {
                return Err(StoreError::MatchNotSwappable);
            }
            let holder_a: Option<String> = tx
                .query_row(
                    "SELECT participant_id FROM match_seats WHERE match_id = ?1 AND slot = ?2",
                    params![match_a.as_str(), slot_a as i64],
                    |r| r.get(0),
                )
                .optional()?;
            let holder_b: Option<String> = tx
                .query_row(
                    "SELECT participant_id FROM match_seats WHERE match_id = ?1 AND slot = ?2",
                    params![match_b.as_str(), slot_b as i64],
                    |r| r.get(0),
                )
                .optional()?;
            let (Some(holder_a), Some(holder_b)) = (holder_a, holder_b) else {
                return Err(StoreError::MatchNotSwappable);
            };
            if holder_a == holder_b {
                return Err(StoreError::MatchNotSwappable);
            }
            let submissions: i64 = tx.query_row(
                "SELECT COUNT(*) FROM result_submissions WHERE match_id IN (?1, ?2)",
                params![match_a.as_str(), match_b.as_str()],
                |r| r.get(0),
            )?;
            if submissions != 0 {
                return Err(StoreError::MatchNotSwappable);
            }
            let now = self.now_ms();
            tx.execute(
                "DELETE FROM match_seats
                 WHERE (match_id = ?1 AND slot = ?2) OR (match_id = ?3 AND slot = ?4)",
                params![
                    match_a.as_str(),
                    slot_a as i64,
                    match_b.as_str(),
                    slot_b as i64
                ],
            )?;
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    match_a.as_str(),
                    tournament_id,
                    slot_a as i64,
                    holder_b.as_str()
                ],
            )?;
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    match_b.as_str(),
                    tournament_id,
                    slot_b as i64,
                    holder_a.as_str()
                ],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "SEATS_SWAPPED",
                Some("round"),
                Some(ma.round_id.as_str()),
                None,
                &json!({
                    "match_a": match_a.as_str(),
                    "slot_a": slot_a,
                    "match_b": match_b.as_str(),
                    "slot_b": slot_b,
                })
                .to_string(),
            )?;
            bump_revision(tx, tournament_id, now)?;
            Ok(())
        })
    }

    /// Assign the BYE to another participant: only the current ACTIVE Swiss
    /// round, only OPEN matches with zero submissions. BYE match winner becomes
    /// the target, the target's seat is taken by the old BYE holder.
    pub fn assign_bye(
        &self,
        tournament_id: &str,
        target: &ParticipantId,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState("tournament is not in progress"));
            }
            let active: Option<(String, String)> = tx
                .query_row(
                    "SELECT id, stage FROM rounds WHERE tournament_id = ?1 AND status = 'ACTIVE'
                     ORDER BY number DESC LIMIT 1",
                    [tournament_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((round_id, stage)) = active else {
                return Err(StoreError::InvalidState("no active round"));
            };
            if stage != "SWISS" {
                return Err(StoreError::InvalidState(
                    "bye swap is only available in Swiss rounds",
                ));
            }
            let mut stmt =
                tx.prepare("SELECT id FROM matches WHERE round_id = ?1 AND status = 'BYE'")?;
            let bye_matches = stmt
                .query_map([&round_id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            if bye_matches.len() != 1 {
                return Err(StoreError::RoundHasNoBye);
            }
            let bye_mid = bye_matches
                .into_iter()
                .next()
                .expect("exactly one bye match");
            let holder: String = tx
                .query_row(
                    "SELECT participant_id FROM match_seats WHERE match_id = ?1 LIMIT 1",
                    [&bye_mid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::CorruptData("bye match has no seat".into()))?;
            if holder == target.as_str() {
                return Ok(()); // already the holder: clean no-op
            }
            let target_match: Option<String> = tx
                .query_row(
                    "SELECT ms.match_id FROM match_seats ms
                     JOIN matches m ON m.id = ms.match_id
                     WHERE ms.participant_id = ?1 AND m.round_id = ?2 AND m.status = 'OPEN'",
                    params![target.as_str(), round_id.as_str()],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(t_mid) = target_match else {
                return Err(StoreError::MatchNotSwappable);
            };
            let t_seats = load_seats(tx, &t_mid)?;
            if t_seats.len() != 2 {
                return Err(StoreError::MatchNotSwappable);
            }
            let submissions: i64 = tx.query_row(
                "SELECT COUNT(*) FROM result_submissions WHERE match_id = ?1",
                [&t_mid],
                |r| r.get(0),
            )?;
            if submissions != 0 {
                return Err(StoreError::MatchNotSwappable);
            }
            let t_slot = t_seats
                .iter()
                .find(|(_, p)| p == target.as_str())
                .map(|(s, _)| *s)
                .ok_or(StoreError::CorruptData("target seat missing".into()))?;
            let (other_slot, other_pid) = t_seats
                .iter()
                .find(|(_, p)| p != target.as_str())
                .map(|(s, p)| (*s, p.clone()))
                .ok_or(StoreError::CorruptData(
                    "target match has no opponent".into(),
                ))?;
            let now = self.now_ms();
            tx.execute(
                "DELETE FROM match_seats WHERE match_id = ?1 OR match_id = ?2",
                params![bye_mid, t_mid],
            )?;
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, 0, ?3)",
                params![bye_mid, tournament_id, target.as_str()],
            )?;
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![t_mid, tournament_id, t_slot as i64, holder.as_str()],
            )?;
            tx.execute(
                "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id)
                 VALUES (?1, ?2, ?3, ?4)",
                params![t_mid, tournament_id, other_slot as i64, other_pid.as_str()],
            )?;
            tx.execute(
                "UPDATE matches SET winner_id = ?2, completed_at = ?3, updated_at = ?3
                 WHERE id = ?1 AND status = 'BYE'",
                params![bye_mid, target.as_str(), now],
            )?;
            tx.execute(
                "UPDATE matches SET updated_at = ?2 WHERE id = ?1",
                params![t_mid, now],
            )?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "BYE_SWAPPED",
                Some("round"),
                Some(round_id.as_str()),
                None,
                &json!({
                    "bye_match_id": bye_mid,
                    "target_match_id": t_mid,
                    "from_participant_id": holder,
                    "to_participant_id": target.as_str(),
                })
                .to_string(),
            )?;
            bump_revision(tx, tournament_id, now)?;
            Ok(())
        })
    }

    // -- presets ---------------------------------------------------------------

    pub fn create_preset(&self, p: CreatePresetParams) -> Result<PresetView, StoreError> {
        let name = validate_preset_name(&p.name)?;
        let series_tag = validate_series_tag(p.series_tag.as_deref())?;
        let swiss_rounds = validate_swiss_rounds(p.swiss_rounds)?;
        let top_cut_size = validate_top_cut_size(p.top_cut_size.unwrap_or(0))?;
        if p.format == Format::SingleElimination
            && (swiss_rounds.is_some() || top_cut_size.is_some())
        {
            return Err(StoreError::Validation {
                field: "format",
                message: "SINGLE_ELIMINATION presets take no swiss_rounds or top_cut_size".into(),
            });
        }
        let tables_count = validate_tables_count(p.tables_count)?;
        let format = p.format;
        self.with_tx(|tx| {
            let now = self.now_ms();
            let id = new_id();
            let inserted = tx.execute(
                "INSERT INTO presets (id, name, series_tag, format, swiss_rounds, top_cut_size, tables_count, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![
                    id,
                    name,
                    series_tag,
                    format_str(format),
                    swiss_rounds.map(|v| v as i64),
                    top_cut_size.map(|v| v as i64),
                    tables_count.map(|v| v as i64),
                    now
                ],
            );
            match inserted {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "PRESET_CREATED",
                Some("preset"),
                Some(id.as_str()),
                None,
                "{}",
            )?;
            load_preset_view(tx, &id)
        })
    }

    pub fn list_presets(&self) -> Result<Vec<PresetView>, StoreError> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare("SELECT id FROM presets ORDER BY created_at ASC, id ASC")?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            ids.into_iter()
                .map(|id| load_preset_view(tx, &id))
                .collect()
        })
    }

    pub fn delete_preset(&self, preset_id: &str) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let now = self.now_ms();
            let deleted = tx.execute("DELETE FROM presets WHERE id = ?1", [preset_id])?;
            if deleted == 0 {
                return Err(StoreError::NotFound { what: "preset" });
            }
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "PRESET_DELETED",
                Some("preset"),
                Some(preset_id),
                None,
                "{}",
            )?;
            Ok(())
        })
    }

    // -- exports + audit ---------------------------------------------------------

    /// JSON export (spec 07 section 5.1): export_version 1.0, ISO-8601 stamps,
    /// everything stored about the subjects, and zero credential fields.
    pub fn export_tournament_json(
        &self,
        tournament_id: &str,
    ) -> Result<serde_json::Value, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            let now = self.now_ms();
            let controller: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = 'controller_display_name'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let participants = load_participant_views(tx, tournament_id)?;
            let mut participants_json = Vec::new();
            for p in &participants {
                let mut stmt = tx.prepare(
                    "SELECT m.id, r.number, m.table_number, m.status, m.winner_id
                     FROM matches m JOIN rounds r ON r.id = m.round_id
                     WHERE m.tournament_id = ?1
                       AND EXISTS (SELECT 1 FROM match_seats ms
                                   WHERE ms.match_id = m.id AND ms.participant_id = ?2)
                     ORDER BY r.number ASC, m.match_index ASC",
                )?;
                let match_rows = stmt
                    .query_map(params![tournament_id, p.id.as_str()], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, Option<String>>(4)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut matches_json = Vec::new();
                for (mid, round_number, table, status, winner) in match_rows {
                    let opponent: Option<String> = tx
                        .query_row(
                            "SELECT pa.display_name FROM match_seats ms
                             JOIN participants pa ON pa.id = ms.participant_id
                             WHERE ms.match_id = ?1 AND ms.participant_id <> ?2",
                            params![mid, p.id.as_str()],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let outcome_json = match winner {
                        Some(w) if w == p.id => json!("WIN"),
                        Some(_) => json!("LOSS"),
                        None => serde_json::Value::Null,
                    };
                    matches_json.push(json!({
                        "match_id": mid,
                        "round": round_number,
                        "table": table.map(|t| t as u32),
                        "opponent": opponent,
                        "outcome": outcome_json,
                        "status": status,
                    }));
                }
                let mut stmt = tx.prepare(
                    "SELECT match_id, outcome, submitted_at FROM result_submissions
                     WHERE tournament_id = ?1 AND participant_id = ?2 ORDER BY id ASC",
                )?;
                let submission_rows = stmt
                    .query_map(params![tournament_id, p.id.as_str()], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let submissions_json: Vec<serde_json::Value> = submission_rows
                    .into_iter()
                    .map(|(mid, outcome, at)| {
                        json!({
                            "match_id": mid,
                            "outcome": outcome,
                            "submitted_at": iso_ms(at),
                        })
                    })
                    .collect();
                participants_json.push(json!({
                    "id": p.id,
                    "display_name": p.display_name,
                    "seed": p.seed,
                    "status": participant_status_str(p.status),
                    // PG14: every subject field of ParticipantView is exported.
                    "entry_round": p.entry_round,
                    "joined_at": iso_ms(p.joined_at),
                    "dropped_at": p.dropped_at.map(iso_ms),
                    "matches": matches_json,
                    "submissions": submissions_json,
                }));
            }
            let mut stmt = tx.prepare(
                "SELECT ra.display_alias, ra.attendance_count, ra.first_seen_at, ra.last_seen_at
                 FROM regular_attendances att
                 JOIN regular_aliases ra ON ra.id = att.alias_id
                 WHERE att.tournament_id = ?1 AND att.participant_id IS NOT NULL
                 GROUP BY ra.id ORDER BY ra.display_alias ASC",
            )?;
            let links = stmt
                .query_map([tournament_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let regulars_json: Vec<serde_json::Value> = links
                .into_iter()
                .map(|(alias, count, first, last)| {
                    json!({
                        "alias": alias,
                        "attendance_count": count,
                        "first_seen_at": iso_ms(first),
                        "last_seen_at": iso_ms(last),
                    })
                })
                .collect();
            let audit_rows = list_audit_events_in_tx(tx, tournament_id)?;
            let audit_json: Vec<serde_json::Value> = audit_rows
                .into_iter()
                .map(|e| {
                    json!({
                        "occurred_at": iso_ms(e.occurred_at),
                        "actor_type": e.actor_type,
                        "action": e.action,
                        "target_kind": e.target_kind,
                        "target_id": e.target_id,
                        "reason": e.reason,
                    })
                })
                .collect();
            Ok(json!({
                "export_version": "1.0",
                "generated_at": iso_ms(now),
                "controller": controller,
                "security_credentials_excluded": true,
                "tournament": {
                    "id": row.id,
                    "name": row.name,
                    "series_tag": row.series_tag,
                    "format": row.format,
                    "state": row.state,
                    "created_at": iso_ms(row.created_at),
                    "completed_at": row.completed_at.map(iso_ms),
                },
                "participants": participants_json,
                "regulars_links": regulars_json,
                "audit_events": audit_json,
            }))
        })
    }

    /// Standings CSV (RFC 4180 quoting + formula-injection guard; zero secrets).
    pub fn export_tournament_csv(&self, tournament_id: &str) -> Result<String, StoreError> {
        let snapshot = self.get_snapshot(tournament_id, None)?;
        let mut out = String::from(
            "rank,display_name,seed,status,match_points,wins,losses,byes,omw_pct,oomw_pct\r\n",
        );
        for row in snapshot.standings {
            let cells = [
                row.rank.to_string(),
                row.display_name.clone(),
                row.seed.to_string(),
                participant_status_str(row.status).to_string(),
                row.match_points.to_string(),
                row.wins.to_string(),
                row.losses.to_string(),
                row.byes.to_string(),
                format!("{:.2}", row.omw_pct),
                format!("{:.2}", row.oomw_pct),
            ];
            let line: Vec<String> = cells.iter().map(|c| csv_cell(c)).collect();
            out.push_str(&line.join(","));
            out.push_str("\r\n");
        }
        Ok(out)
    }

    /// The append-only audit trail of one tournament.
    pub fn list_audit_events(
        &self,
        tournament_id: &str,
    ) -> Result<Vec<AuditEventView>, StoreError> {
        self.with_tx(|tx| list_audit_events_in_tx(tx, tournament_id))
    }
}

fn load_preset_view(tx: &Transaction, preset_id: &str) -> Result<PresetView, StoreError> {
    tx.query_row(
        "SELECT id, name, format, swiss_rounds, top_cut_size, tables_count, series_tag, created_at, updated_at
         FROM presets WHERE id = ?1",
        [preset_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        },
    )
    .optional()?
    .ok_or(StoreError::NotFound { what: "preset" })
    .and_then(
        |(id, name, format, swiss, cut, tables, series, created_at, updated_at)| {
            Ok(PresetView {
                id,
                name,
                format: parse_format(&format)?,
                swiss_rounds: swiss.map(|v| v as u32),
                top_cut_size: cut.map(|v| v as u32),
                tables_count: tables.map(|v| v as u32),
                series_tag: series,
                created_at,
                updated_at,
            })
        },
    )
}

fn list_audit_events_in_tx(
    tx: &Transaction,
    tournament_id: &str,
) -> Result<Vec<AuditEventView>, StoreError> {
    let mut stmt = tx.prepare(
        "SELECT id, tournament_id, occurred_at, actor_type, action, target_kind, target_id, reason, detail_json
         FROM audit_events WHERE tournament_id = ?1 ORDER BY occurred_at ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([tournament_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, String>(8)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(id, tid, occurred_at, actor_type, action, target_kind, target_id, reason, detail)| {
                Ok(AuditEventView {
                    id,
                    tournament_id: tid,
                    occurred_at,
                    actor_type,
                    action,
                    target_kind,
                    target_id,
                    reason,
                    detail: serde_json::from_str(&detail).unwrap_or(json!({})),
                })
            },
        )
        .collect()
}

fn vote_outcome_of(
    tx: &Transaction,
    match_id: &str,
    me: &ParticipantId,
) -> Result<Option<(String, i64)>, StoreError> {
    let vote: Option<(String, i64)> = tx
        .query_row(
            "SELECT outcome, submitted_at FROM result_submissions
             WHERE match_id = ?1 AND participant_id = ?2",
            params![match_id, me.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(vote)
}

// ---------------------------------------------------------------------------
// hb-server (t3) additive helpers
//
// Narrow read/write exports the HTTP layer needs that the t2 surface did not
// expose. They follow every standing rule of this crate: one BEGIN IMMEDIATE
// transaction per write, hb-core DTOs on the way out, hard DELETE for
// credentials, and no new audit actions (the migration's audit action CHECK
// list is closed, so LOBBY config patches, preset patches and event deletion
// carry no extra audit row).
// ---------------------------------------------------------------------------

/// Admin-only metrics behind GET /api/admin/tournaments/:id
/// (AdminSnapshotEnvelope.submissions_by_match and credential counters).
#[derive(Clone, Debug)]
pub struct AdminMetrics {
    /// match_id -> every immutable submission, ordered by insertion.
    pub submissions_by_match: Vec<(String, Vec<SubmissionView>)>,
    pub active_participant_sessions: u64,
    pub active_recovery_tokens: u64,
}

/// LOBBY configuration patch behind PATCH /api/admin/tournaments/:id.
/// series_tag = Some(None) clears the tag; top_cut_size = Some(0) clears the
/// cut; round_count = Some(0) resets to the engine default.
#[derive(Clone, Debug, Default)]
pub struct UpdateTournamentParams {
    pub name: Option<String>,
    pub series_tag: Option<Option<String>>,
    pub round_count: Option<u32>,
    pub top_cut_size: Option<u32>,
    pub max_participants: Option<u32>,
    pub registration_open: Option<bool>,
}

/// Preset patch behind PATCH /api/admin/presets/:id (same
/// optional-of-optional semantics as UpdateTournamentParams).
#[derive(Clone, Debug, Default)]
pub struct UpdatePresetParams {
    pub name: Option<String>,
    pub series_tag: Option<Option<String>>,
    pub format: Option<Format>,
    pub swiss_rounds: Option<Option<u32>>,
    pub top_cut_size: Option<Option<u32>>,
    pub tables_count: Option<Option<u32>>,
}

/// A freshly minted participant session: the raw token exists exactly once
/// and the caller places it into the HttpOnly cookie immediately.
#[derive(Clone, Debug)]
pub struct SessionMint {
    pub token: String,
    pub expires_at: i64,
}

/// Result of the one-click Forget behind POST /api/admin/regulars/:id/forget
/// (B6): the new label, how many roster rows were renamed, and EVERY tournament
/// the alias touched (each had its revision bumped; the transport publishes one
/// SSE revision per id). Empty for an already-forgotten alias.
#[derive(Clone, Debug)]
pub struct ForgetRegularOutcome {
    pub label: String,
    pub participants_anonymized: u64,
    pub tournament_ids: Vec<String>,
}

impl Store {
    /// Submissions + active credential counters for the admin snapshot view.
    pub fn admin_metrics(&self, tournament_id: &str) -> Result<AdminMetrics, StoreError> {
        self.with_tx(|tx| {
            load_tournament_row(tx, tournament_id)?;
            let mut stmt = tx.prepare(
                "SELECT match_id, participant_id, outcome, submitted_at FROM result_submissions
                 WHERE tournament_id = ?1 ORDER BY id ASC",
            )?;
            let rows = stmt
                .query_map([tournament_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut by_match: BTreeMap<String, Vec<SubmissionView>> = BTreeMap::new();
            for (match_id, participant_id, outcome, submitted_at) in rows {
                by_match.entry(match_id).or_default().push(SubmissionView {
                    participant_id,
                    outcome: parse_outcome_str(&outcome)?,
                    submitted_at,
                });
            }
            let now = self.now_ms();
            let sessions: i64 = tx.query_row(
                "SELECT COUNT(*) FROM participant_sessions
                 WHERE tournament_id = ?1 AND revoked_at IS NULL AND expires_at > ?2",
                params![tournament_id, now],
                |r| r.get(0),
            )?;
            let recovery: i64 = tx.query_row(
                "SELECT COUNT(*) FROM recovery_tokens
                 WHERE tournament_id = ?1 AND redeemed_at IS NULL AND expires_at > ?2",
                params![tournament_id, now],
                |r| r.get(0),
            )?;
            Ok(AdminMetrics {
                submissions_by_match: by_match.into_iter().collect(),
                active_participant_sessions: sessions as u64,
                active_recovery_tokens: recovery as u64,
            })
        })
    }

    /// LOBBY-only configuration patch (name, series tag, format-specific
    /// fields, cap, registration toggle). Revision bumps so SSE clients
    /// refetch the public view.
    pub fn update_tournament(
        &self,
        tournament_id: &str,
        p: UpdateTournamentParams,
    ) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "LOBBY" {
                return Err(StoreError::InvalidState(
                    "configuration changes are only possible in LOBBY",
                ));
            }
            let name = match &p.name {
                Some(raw) => validate_tournament_name(raw)?,
                None => row.name.clone(),
            };
            let series_tag = match &p.series_tag {
                None => row.series_tag.clone(),
                Some(None) => None,
                Some(Some(raw)) => validate_series_tag(Some(raw.as_str()))?,
            };
            let round_count = match p.round_count {
                None => row.round_count,
                Some(0) => 0,
                Some(v) => validate_swiss_rounds(Some(v))?.unwrap_or(0),
            };
            let top_cut_size = match p.top_cut_size {
                None => row.top_cut_size,
                Some(v) => validate_top_cut_size(v)?,
            };
            let max_participants = match p.max_participants {
                None => row.max_participants,
                Some(v) => {
                    if !(2..=256).contains(&v) {
                        return Err(StoreError::Validation {
                            field: "max_participants",
                            message: "max_participants must be between 2 and 256".into(),
                        });
                    }
                    v
                }
            };
            if row.format == "SINGLE_ELIMINATION" && (round_count != 0 || top_cut_size.is_some()) {
                return Err(StoreError::Validation {
                    field: "format",
                    message: "SINGLE_ELIMINATION takes no swiss_rounds or top_cut_size".into(),
                });
            }
            let registration_open = p.registration_open.unwrap_or(row.registration_open);
            let now = self.now_ms();
            tx.execute(
                "UPDATE tournaments SET name = ?2, series_tag = ?3, round_count = ?4,
                        top_cut_size = ?5, max_participants = ?6, registration_open = ?7,
                        revision = revision + 1, updated_at = ?8
                 WHERE id = ?1 AND state = 'LOBBY'",
                params![
                    tournament_id,
                    name,
                    series_tag,
                    round_count as i64,
                    top_cut_size.map(|v| v as i64),
                    max_participants as i64,
                    registration_open as i64,
                    now
                ],
            )?;
            let row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }

    /// Delete a COMPLETED event after the organizer typed its exact name:
    /// one transaction (FKs cascade rounds/matches/participants/credentials/
    /// audit rows), the TV pin setting is cleared when it pointed here, and
    /// the WAL is truncated afterwards so nothing lingers on disk.
    ///
    /// The audit log is append-only BY TRIGGER; its rows cascade away with the
    /// event, so the two audit guard triggers are dropped and recreated inside
    /// this one transaction (spec 04: "trigger drop and recreate; cascade").
    /// The append-only guarantee is only lifted for this single atomic delete.
    pub fn delete_tournament(
        &self,
        tournament_id: &str,
        confirm_name: &str,
    ) -> Result<(), StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state != "COMPLETED" {
                return Err(StoreError::InvalidState(
                    "only a completed event can be deleted",
                ));
            }
            if confirm_name != row.name {
                return Err(StoreError::Validation {
                    field: "confirm_name",
                    message: "confirm_name does not match the event name".into(),
                });
            }
            tx.execute("DROP TRIGGER audit_events_no_update", [])?;
            tx.execute("DROP TRIGGER audit_events_no_delete", [])?;
            let deleted = tx.execute("DELETE FROM tournaments WHERE id = ?1", [tournament_id])?;
            tx.execute(
                "CREATE TRIGGER audit_events_no_update
                 BEFORE UPDATE ON audit_events
                 BEGIN
                   SELECT RAISE(ABORT, 'audit_events is append-only');
                 END",
                [],
            )?;
            tx.execute(
                "CREATE TRIGGER audit_events_no_delete
                 BEFORE DELETE ON audit_events
                 BEGIN
                   SELECT RAISE(ABORT, 'audit_events is append-only');
                 END",
                [],
            )?;
            if deleted == 0 {
                return Err(StoreError::NotFound { what: "tournament" });
            }
            tx.execute(
                "DELETE FROM app_settings WHERE key = 'tv_pinned_tournament_id' AND value = ?1",
                [tournament_id],
            )?;
            // Spec state table: DELETE_EVENT writes one global TOURNAMENT_DELETED row.
            audit(
                tx,
                None,
                self.now_ms(),
                "ORGANIZER",
                "TOURNAMENT_DELETED",
                Some("tournament"),
                Some(tournament_id),
                None,
                &json!({ "cause": "ORGANIZER" }).to_string(),
            )?;
            Ok(())
        })?;
        self.wal_checkpoint_truncate()?;
        Ok(())
    }

    /// Preset patch: validates exactly like create (format guards included).
    pub fn update_preset(
        &self,
        preset_id: &str,
        p: UpdatePresetParams,
    ) -> Result<PresetView, StoreError> {
        self.with_tx(|tx| {
            let current = load_preset_view(tx, preset_id)?;
            let name = match &p.name {
                Some(raw) => validate_preset_name(raw)?,
                None => current.name.clone(),
            };
            let series_tag = match &p.series_tag {
                None => current.series_tag.clone(),
                Some(None) => None,
                Some(Some(raw)) => validate_series_tag(Some(raw.as_str()))?,
            };
            let format = p.format.unwrap_or(current.format);
            let swiss_rounds = match &p.swiss_rounds {
                None => current.swiss_rounds,
                Some(None) => None,
                Some(Some(v)) => validate_swiss_rounds(Some(*v))?,
            };
            let top_cut_size = match &p.top_cut_size {
                None => current.top_cut_size,
                Some(None) => None,
                Some(Some(v)) => validate_top_cut_size(*v)?,
            };
            let tables_count = match &p.tables_count {
                None => current.tables_count,
                Some(None) => None,
                Some(Some(v)) => validate_tables_count(Some(*v))?,
            };
            if format == Format::SingleElimination
                && (swiss_rounds.is_some() || top_cut_size.is_some())
            {
                return Err(StoreError::Validation {
                    field: "format",
                    message: "SINGLE_ELIMINATION presets take no swiss_rounds or top_cut_size"
                        .into(),
                });
            }
            let now = self.now_ms();
            let updated = tx.execute(
                "UPDATE presets SET name = ?2, series_tag = ?3, format = ?4, swiss_rounds = ?5,
                        top_cut_size = ?6, tables_count = ?7, updated_at = ?8
                 WHERE id = ?1",
                params![
                    preset_id,
                    name,
                    series_tag,
                    format_str(format),
                    swiss_rounds.map(|v| v as i64),
                    top_cut_size.map(|v| v as i64),
                    tables_count.map(|v| v as i64),
                    now
                ],
            );
            match updated {
                Ok(_) => {}
                Err(err) if is_unique_violation(&err) => return Err(StoreError::NameTaken),
                Err(err) => return Err(err.into()),
            }
            load_preset_view(tx, preset_id)
        })
    }

    /// Raw app_settings read (no audit). Value semantics live with the caller:
    /// an empty string reads back as an unset controller display name.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        if key.is_empty() || key.len() > 64 {
            return Err(StoreError::Validation {
                field: "key",
                message: "setting key must be 1..=64 bytes".into(),
            });
        }
        self.with_tx(|tx| {
            Ok(tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = ?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    /// Raw app_settings upsert with the SETTINGS_UPDATED audit row.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        if key.is_empty() || key.len() > 64 {
            return Err(StoreError::Validation {
                field: "key",
                message: "setting key must be 1..=64 bytes".into(),
            });
        }
        self.with_tx(|tx| {
            let now = self.now_ms();
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value,
                     updated_at = excluded.updated_at",
                params![key, value, now],
            )?;
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "SETTINGS_UPDATED",
                Some("app_settings"),
                Some(key),
                None,
                "{}",
            )?;
            Ok(())
        })
    }

    /// Rotate an already-joined participant's session: hard DELETE of every
    /// prior row for the participant, one fresh 12 h mint. No revision bump.
    pub fn rotate_participant_session(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<SessionMint, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return Err(StoreError::InvalidState("tournament is completed"));
            }
            load_participant_row(tx, tournament_id, participant_id)?;
            let now = self.now_ms();
            tx.execute(
                "DELETE FROM participant_sessions WHERE participant_id = ?1 AND tournament_id = ?2",
                params![participant_id.as_str(), tournament_id],
            )?;
            let token =
                insert_participant_session(tx, tournament_id, participant_id.as_str(), now)?;
            Ok(SessionMint {
                token,
                expires_at: now + crate::security::SESSION_TTL_MS,
            })
        })
    }

    /// Resolve a participant session AND return its absolute expiry, so the
    /// server can echo session_expires_at without guessing.
    pub fn resolve_participant_session_detailed(
        &self,
        tournament_id: &str,
        raw_token: &str,
    ) -> Result<(ParticipantId, i64), StoreError> {
        let hash = sha256_hex(raw_token.as_bytes());
        self.with_tx(|tx| {
            let now = self.now_ms();
            let found: Option<(i64, String, i64)> = tx
                .query_row(
                    "SELECT s.id, s.participant_id, s.expires_at FROM participant_sessions s
                     JOIN tournaments t ON t.id = s.tournament_id
                     WHERE s.tournament_id = ?1 AND s.token_hash = ?2
                       AND s.revoked_at IS NULL AND s.expires_at > ?3 AND t.state <> 'COMPLETED'",
                    params![tournament_id, hash, now],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((session_id, participant_id, expires_at)) = found else {
                return Err(StoreError::SessionInvalid);
            };
            tx.execute(
                "UPDATE participant_sessions SET last_seen_at = ?2 WHERE id = ?1",
                params![session_id, now],
            )?;
            Ok((ParticipantId::new(participant_id), expires_at))
        })
    }

    /// Hard DELETE every participant session of one participant (session
    /// revoke/expire; identity-free, no audit row, no revision bump).
    pub fn revoke_participant_sessions(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<u64, StoreError> {
        self.with_tx(|tx| {
            let deleted = tx.execute(
                "DELETE FROM participant_sessions WHERE participant_id = ?1 AND tournament_id = ?2",
                params![participant_id.as_str(), tournament_id],
            )?;
            Ok(deleted as u64)
        })
    }

    /// One-click Forget for a single participant (B6, C2, PG11): the display
    /// name + name_key are replaced in place with a monotonic "Anonymous Player
    /// #N" label; seeds, the match graph and standings stay untouched.
    ///
    /// Every regular alias linked to this participant through
    /// `regular_attendances.participant_id` is Forgotten FIRST with the shared
    /// alias logic, so the alias and all of ITS linked rosters (other events)
    /// receive the same label and every affected tournament's revision bumps
    /// exactly once. The WAL is truncated afterwards (PG11). The returned
    /// `tournament_ids` are every roster that changed - the transport publishes
    /// one SSE revision per id. Already-forgotten participants are an idempotent
    /// no-op (no counter, no revision, no audit).
    pub fn forget_participant(
        &self,
        tournament_id: &str,
        participant_id: &ParticipantId,
    ) -> Result<ForgetParticipantOutcome, StoreError> {
        let outcome = self.with_tx(|tx| {
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            if participant.anonymized_at.is_some() {
                return Ok(ForgetParticipantOutcome {
                    participant: participant_view(&participant),
                    label: participant.display_name,
                    tournament_ids: Vec::new(),
                });
            }
            let now = self.now_ms();
            // 1. Forget every regular alias linked to this participant.
            let linked: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT alias_id FROM regular_attendances WHERE participant_id = ?1
                     ORDER BY alias_id ASC",
                )?;
                stmt.query_map([participant_id.as_str()], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut tournament_ids: Vec<String> = Vec::new();
            for alias_id in &linked {
                let alias_outcome = crate::regulars::forget_regular_in_tx(tx, alias_id, now)?;
                for tid in alias_outcome.tournament_ids {
                    if !tournament_ids.contains(&tid) {
                        tournament_ids.push(tid);
                    }
                }
            }
            // 2. No linked alias claimed this participant: allocate its own label.
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            let label = if participant.anonymized_at.is_some() {
                participant.display_name.clone()
            } else {
                let label = next_anon_label(tx, now)?;
                let name_key = hb_core::validation::normalize_key(&label);
                tx.execute(
                    "UPDATE participants SET display_name = ?2, name_key = ?3, anonymized_at = ?4
                     WHERE id = ?1 AND tournament_id = ?5",
                    params![
                        participant_id.as_str(),
                        label.as_str(),
                        name_key.as_str(),
                        now,
                        tournament_id
                    ],
                )?;
                audit(
                    tx,
                    Some(tournament_id),
                    now,
                    "ORGANIZER",
                    "REGULAR_FORGOTTEN",
                    Some("participant"),
                    Some(participant_id.as_str()),
                    None,
                    &json!({
                        "participant_ids": [participant_id.as_str()],
                        "anon_label": label,
                    })
                    .to_string(),
                )?;
                label
            };
            // Exactly one revision bump for THIS tournament per public mutation.
            let already_bumped = tournament_ids.iter().any(|tid| tid == tournament_id);
            if !already_bumped {
                bump_revision(tx, tournament_id, now)?;
            }
            if !already_bumped {
                tournament_ids.push(tournament_id.to_string());
            }
            let participant = load_participant_row(tx, tournament_id, participant_id)?;
            Ok(ForgetParticipantOutcome {
                participant: participant_view(&participant),
                label,
                tournament_ids,
            })
        })?;
        self.wal_checkpoint_truncate()?;
        Ok(outcome)
    }

    /// Read-only liveness probe for a participant cookie (B8): Some((participant,
    /// expires_at)) when the SHA-256 hash is live for this tournament - not
    /// revoked, not expired, tournament not COMPLETED - else None. Never writes
    /// (no `last_seen_at` touch, no write lock), so an SSE stream can re-verify
    /// its viewer on every revision tick and downgrade `me` to null the moment
    /// the session is revoked, purged or expired.
    pub fn participant_session_is_live(
        &self,
        tournament_id: &str,
        raw_token: &str,
    ) -> Result<Option<(ParticipantId, i64)>, StoreError> {
        let hash = sha256_hex(raw_token.as_bytes());
        let now = self.now_ms();
        let conn = self.conn.lock().expect("store connection mutex poisoned");
        let found: Option<(String, i64)> = conn
            .query_row(
                "SELECT s.participant_id, s.expires_at FROM participant_sessions s
                 JOIN tournaments t ON t.id = s.tournament_id
                 WHERE s.tournament_id = ?1 AND s.token_hash = ?2
                   AND s.revoked_at IS NULL AND s.expires_at > ?3 AND t.state <> 'COMPLETED'",
                params![tournament_id, hash, now],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(found
            .map(|(participant_id, expires_at)| (ParticipantId::new(participant_id), expires_at)))
    }

    /// B15 / PG12 / PG13 retention sweeps, ONE transaction, using the injected
    /// clock: expired / revoked / redeemed sessions and recovery tokens are
    /// hard-deleted; regular aliases inactive for `regulars_retention_days` are
    /// auto-ANONYMIZED (never auto-deleted) with one REGULAR_RETENTION_SWEEP
    /// audit row when any were swept; COMPLETED events older than
    /// `tournament_retention_days` are hard-deleted (cascade, TV pin cleared).
    /// The WAL is truncated afterwards whenever anything was purged.
    pub fn run_retention_sweeps(&self) -> Result<RetentionSweepReport, StoreError> {
        let report = self.with_tx(|tx| {
            let now = self.now_ms();
            let mut report = RetentionSweepReport::default();
            report.expired_participant_sessions = tx.execute(
                "DELETE FROM participant_sessions WHERE expires_at <= ?1 OR revoked_at IS NOT NULL",
                [now],
            )? as u64;
            report.expired_recovery_tokens = tx.execute(
                "DELETE FROM recovery_tokens WHERE expires_at <= ?1 OR redeemed_at IS NOT NULL",
                [now],
            )? as u64;
            report.expired_admin_sessions = tx.execute(
                "DELETE FROM admin_sessions WHERE expires_at <= ?1 OR revoked_at IS NOT NULL",
                [now],
            )? as u64;

            // PG12: inactive regulars are anonymized to "Anonymous Player #N".
            let retention_days = crate::regulars::regulars_retention_days_in_tx(tx)? as i64;
            let cutoff = now - retention_days * 86_400_000;
            let stale: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM regular_aliases
                     WHERE anonymized_at IS NULL AND merged_into_id IS NULL AND last_seen_at < ?1
                     ORDER BY last_seen_at ASC, id ASC",
                )?;
                stmt.query_map([cutoff], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for alias_id in &stale {
                crate::regulars::forget_regular_in_tx(tx, alias_id, now)?;
                report.regular_aliases_anonymized += 1;
            }
            if report.regular_aliases_anonymized > 0 {
                audit(
                    tx,
                    None,
                    now,
                    "SYSTEM",
                    "REGULAR_RETENTION_SWEEP",
                    Some("app_settings"),
                    Some("regulars_retention_days"),
                    None,
                    &json!({
                        "aliases_anonymized": report.regular_aliases_anonymized,
                        "retention_days": retention_days,
                    })
                    .to_string(),
                )?;
            }

            // PG13: completed events past tournament_retention_days are deleted.
            let tournament_days =
                crate::regulars::tournament_retention_days_in_tx(tx)? as i64;
            let tournament_cutoff = now - tournament_days * 86_400_000;
            let expired_events: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM tournaments
                     WHERE state = 'COMPLETED' AND completed_at IS NOT NULL AND completed_at < ?1
                     ORDER BY completed_at ASC, id ASC",
                )?;
                stmt.query_map([tournament_cutoff], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            if !expired_events.is_empty() {
                tx.execute("DROP TRIGGER audit_events_no_update", [])?;
                tx.execute("DROP TRIGGER audit_events_no_delete", [])?;
                for tid in &expired_events {
                    tx.execute("DELETE FROM tournaments WHERE id = ?1", [tid])?;
                    tx.execute(
                        "DELETE FROM app_settings WHERE key = 'tv_pinned_tournament_id' AND value = ?1",
                        [tid],
                    )?;
                }
                tx.execute(
                    "CREATE TRIGGER audit_events_no_update
                     BEFORE UPDATE ON audit_events
                     BEGIN
                       SELECT RAISE(ABORT, 'audit_events is append-only');
                     END",
                    [],
                )?;
                tx.execute(
                    "CREATE TRIGGER audit_events_no_delete
                     BEFORE DELETE ON audit_events
                     BEGIN
                       SELECT RAISE(ABORT, 'audit_events is append-only');
                     END",
                    [],
                )?;
                for tid in &expired_events {
                    audit(
                        tx,
                        None,
                        now,
                        "SYSTEM",
                        "TOURNAMENT_DELETED",
                        Some("tournament"),
                        Some(tid.as_str()),
                        None,
                        &json!({ "cause": "RETENTION_SWEEP", "retention_days": tournament_days })
                            .to_string(),
                    )?;
                }
                report.tournaments_deleted = expired_events.len() as u64;
            }
            Ok(report)
        })?;
        if report.anything_purged() {
            self.wal_checkpoint_truncate()?;
        }
        Ok(report)
    }

    /// CONCLUDE with force: void every unresolved match (C3 ForcedVoid) and
    /// conclude + purge credentials in ONE transaction. Submissions of
    /// PENDING_CONFIRM matches are deleted first (the immutability trigger
    /// allows exactly that delete); DISPUTED submissions are immutable
    /// evidence and remain.
    pub fn conclude_tournament_forced(
        &self,
        tournament_id: &str,
    ) -> Result<TournamentSummary, StoreError> {
        self.with_tx(|tx| {
            let row = load_tournament_row(tx, tournament_id)?;
            if row.state == "COMPLETED" {
                return summary_of(tx, &row);
            }
            if row.state != "IN_PROGRESS" {
                return Err(StoreError::InvalidState(
                    "only an in-progress tournament can be concluded",
                ));
            }
            let now = self.now_ms();
            void_unresolved_matches(tx, tournament_id, now)?;
            conclude_in_tx(tx, tournament_id, now, "TOURNAMENT_CONCLUDED")?;
            let row = load_tournament_row(tx, tournament_id)?;
            summary_of(tx, &row)
        })
    }

    /// Hard DELETE every organizer session (passcode rotation): all admin
    /// cookies die at commit, the caller re-authenticates with the new
    /// passcode.
    pub fn revoke_all_admin_sessions(&self) -> Result<u64, StoreError> {
        self.with_tx(|tx| Ok(tx.execute("DELETE FROM admin_sessions", [])? as u64))
    }
}
