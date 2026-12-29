//! Organizer-local regulars: attendance tally, merge, counter check-in with a
//! single-use pass QR, retention setting and 1-click Forget that replaces every
//! occurrence with a monotonic "Anonymous Player #N" while keeping the match
//! graph and standings intact (spec 05 section 5.9, 07 section 4).
//!
//! Zero browser tracking: no cookie, token, device, IP or fingerprint column
//! exists anywhere in this module; the alias is pure organizer bookkeeping.

use hb_core::dto::{ParticipantView, RegularAliasView};
use hb_core::validation::{normalize_key, validate_display_name};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::json;

use crate::ops::{
    ForgetRegularOutcome, audit, bump_revision, load_participant_row, load_tournament_row,
    next_anon_label, participant_view,
};
use crate::security::{is_unique_violation, mint_recovery_token_tx, new_id};
use crate::{Store, StoreError};

/// Returned by counter_checkin: the participant row plus the raw single-use
/// 5-minute pass code (QR URL payload) - it exists exactly once.
#[derive(Clone, Debug)]
pub struct CounterCheckinOutcome {
    pub participant: ParticipantView,
    pub pass_code: String,
}

const RETENTION_KEY: &str = "regulars_retention_days";
const TOURNAMENT_RETENTION_KEY: &str = "tournament_retention_days";
const DEFAULT_RETENTION_DAYS: u32 = 90;
const LEGAL_RETENTION_DAYS: [u32; 5] = [7, 30, 90, 180, 365];

/// regulars_retention_days as stored (default 90); read inside a caller's transaction.
pub(crate) fn regulars_retention_days_in_tx(tx: &Transaction) -> Result<u32, StoreError> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [RETENTION_KEY],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|v| v.parse::<u32>().ok()).unwrap_or(DEFAULT_RETENTION_DAYS))
}

/// tournament_retention_days as stored (default 365); read inside a caller's transaction.
pub(crate) fn tournament_retention_days_in_tx(tx: &Transaction) -> Result<u32, StoreError> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [TOURNAMENT_RETENTION_KEY],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(crate::ops::DEFAULT_TOURNAMENT_RETENTION_DAYS))
}

#[derive(Clone, Debug)]
#[allow(dead_code)] // alias_key is the uniqueness handle; ops use lookups by key
struct AliasRow {
    id: String,
    display_alias: String,
    alias_key: String,
    first_seen_at: i64,
    last_seen_at: i64,
    attendance_count: u32,
    merged_into_id: Option<String>,
    anonymized_at: Option<i64>,
}

fn alias_row_from(row: &rusqlite::Row) -> rusqlite::Result<AliasRow> {
    Ok(AliasRow {
        id: row.get(0)?,
        display_alias: row.get(1)?,
        alias_key: row.get(2)?,
        first_seen_at: row.get(3)?,
        last_seen_at: row.get(4)?,
        attendance_count: row.get::<_, i64>(5)? as u32,
        merged_into_id: row.get(6)?,
        anonymized_at: row.get(7)?,
    })
}

const ALIAS_COLUMNS: &str =
    "id, display_alias, alias_key, first_seen_at, last_seen_at, attendance_count, merged_into_id, anonymized_at";

fn load_alias(tx: &Transaction, regular_id: &str) -> Result<AliasRow, StoreError> {
    let sql = format!("SELECT {ALIAS_COLUMNS} FROM regular_aliases WHERE id = ?1");
    tx.query_row(&sql, [regular_id], alias_row_from)
        .optional()?
        .ok_or(StoreError::NotFound { what: "regular" })
}

fn find_alias_by_key(tx: &Transaction, alias_key: &str) -> Result<Option<AliasRow>, StoreError> {
    let sql = format!("SELECT {ALIAS_COLUMNS} FROM regular_aliases WHERE alias_key = ?1");
    tx.query_row(&sql, [alias_key], alias_row_from)
        .optional()
        .map_err(StoreError::from)
}

fn alias_view(row: &AliasRow) -> RegularAliasView {
    RegularAliasView {
        id: row.id.clone(),
        display_alias: row.display_alias.clone(),
        first_seen_at: row.first_seen_at,
        last_seen_at: row.last_seen_at,
        attendance_count: row.attendance_count,
        merged_into_id: row.merged_into_id.clone(),
        anonymized_at: row.anonymized_at,
    }
}

/// attendance_count / first_seen_at / last_seen_at are transactionally
/// maintained denormalizations of regular_attendances (tests assert equality).
fn recompute_alias_tally(
    tx: &Transaction,
    alias_id: &str,
    now: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE regular_aliases SET
            attendance_count = (SELECT COUNT(*) FROM regular_attendances WHERE alias_id = ?1),
            first_seen_at = MIN(first_seen_at,
                COALESCE((SELECT MIN(checked_in_at) FROM regular_attendances WHERE alias_id = ?1), first_seen_at)),
            last_seen_at = MAX(last_seen_at,
                COALESCE((SELECT MAX(checked_in_at) FROM regular_attendances WHERE alias_id = ?1), last_seen_at)),
            updated_at = ?2
         WHERE id = ?1",
        params![alias_id, now],
    )?;
    Ok(())
}

fn insert_attendance(
    tx: &Transaction,
    alias_id: &str,
    tournament_id: &str,
    participant_id: Option<&str>,
    now: i64,
    source: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO regular_attendances (alias_id, tournament_id, participant_id, checked_in_at, source)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(alias_id, tournament_id) DO NOTHING",
        params![alias_id, tournament_id, participant_id, now, source],
    )?;
    Ok(())
}

impl Store {
    /// Record one organizer-tallied attendance for an alias at a tournament
    /// (find-or-create the alias by its normalized key; per-event dedupe).
    ///
    /// B6 linkage: `participant_id` is stored on `regular_attendances` so Forget
    /// / Anonymize can reach the linked roster row. When omitted, the ACTIVE
    /// participant of THIS tournament whose `name_key` equals the alias key is
    /// linked instead (the tally route tallies by name). An explicit id must
    /// belong to the tournament (404 otherwise).
    pub fn record_attendance(
        &self,
        alias_name: &str,
        tournament_id: &str,
        participant_id: Option<&str>,
    ) -> Result<RegularAliasView, StoreError> {
        let validated = validate_display_name(alias_name)?;
        self.with_tx(|tx| {
            load_tournament_row(tx, tournament_id)?;
            let now = self.now_ms();
            let alias_key = normalize_key(&validated.display_name);
            let participant_id: Option<String> = match participant_id {
                Some(pid) => {
                    load_participant_row(tx, tournament_id, &hb_core::domain::ParticipantId::new(pid.to_string()))?;
                    Some(pid.to_string())
                }
                None => tx
                    .query_row(
                        "SELECT id FROM participants
                         WHERE tournament_id = ?1 AND name_key = ?2 AND status = 'ACTIVE'
                           AND anonymized_at IS NULL
                         ORDER BY seed ASC LIMIT 1",
                        params![tournament_id, alias_key],
                        |r| r.get(0),
                    )
                    .optional()?,
            };
            let alias = match find_alias_by_key(tx, &alias_key)? {
                Some(alias) => {
                    if alias.merged_into_id.is_some() {
                        return Err(StoreError::InvalidState(
                            "this alias was merged into another regular",
                        ));
                    }
                    if alias.anonymized_at.is_some() {
                        return Err(StoreError::InvalidState(
                            "this alias is anonymized; check in by name instead",
                        ));
                    }
                    alias
                }
                None => {
                    let id = new_id();
                    let inserted = tx.execute(
                        "INSERT INTO regular_aliases (id, display_alias, alias_key, first_seen_at, last_seen_at,
                                attendance_count, merged_into_id, anonymized_at, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?4, 0, NULL, NULL, ?4, ?4)",
                        params![id, validated.display_name, alias_key, now],
                    );
                    match inserted {
                        Ok(_) => {}
                        Err(err) if is_unique_violation(&err) => {
                            return Err(StoreError::NameTaken)
                        }
                        Err(err) => return Err(err.into()),
                    }
                    load_alias(tx, &id)?
                }
            };
            insert_attendance(
                tx,
                alias.id.as_str(),
                tournament_id,
                participant_id.as_deref(),
                now,
                "ORGANIZER_TALLY",
            )?;
            recompute_alias_tally(tx, alias.id.as_str(), now)?;
            audit(
                tx,
                Some(tournament_id),
                now,
                "ORGANIZER",
                "REGULAR_TALLY_RECORDED",
                Some("regular_alias"),
                Some(alias.id.as_str()),
                None,
                &json!({ "source": "ORGANIZER_TALLY" }).to_string(),
            )?;
            let fresh = load_alias(tx, alias.id.as_str())?;
            Ok(alias_view(&fresh))
        })
    }

    /// The organizer's regulars list (merged tombstones included, flagged by
    /// merged_into_id; anonymized rows show only their Anonymous label).
    pub fn list_regulars(&self) -> Result<Vec<RegularAliasView>, StoreError> {
        self.with_tx(|tx| {
            let mut stmt =
                tx.prepare("SELECT id FROM regular_aliases ORDER BY first_seen_at ASC, id ASC")?;
            let ids = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            ids.into_iter()
                .map(|id| Ok(alias_view(&load_alias(tx, &id)?)))
                .collect()
        })
    }

    /// Merge two regulars: attendances move to the target with per-event dedupe,
    /// the source becomes a merged tombstone that can never match a live alias
    /// key again. Historical participants are NOT renamed by a merge.
    pub fn merge_regulars(
        &self,
        source_id: &str,
        target_id: &str,
    ) -> Result<RegularAliasView, StoreError> {
        self.with_tx(|tx| {
            if source_id == target_id {
                return Err(StoreError::InvalidState(
                    "cannot merge a regular into itself",
                ));
            }
            let source = load_alias(tx, source_id)?;
            let target = load_alias(tx, target_id)?;
            if source.merged_into_id.is_some() {
                return Err(StoreError::InvalidState(
                    "the source regular is already merged",
                ));
            }
            if target.merged_into_id.is_some() {
                return Err(StoreError::InvalidState(
                    "cannot merge into an already-merged regular",
                ));
            }
            let now = self.now_ms();
            let moved = tx.execute(
                "INSERT INTO regular_attendances (alias_id, tournament_id, participant_id, checked_in_at, source)
                 SELECT ?1, tournament_id, participant_id, checked_in_at, source
                 FROM regular_attendances WHERE alias_id = ?2
                 ON CONFLICT(alias_id, tournament_id) DO NOTHING",
                params![target.id.as_str(), source.id.as_str()],
            )? as i64;
            tx.execute(
                "DELETE FROM regular_attendances WHERE alias_id = ?1",
                [source.id.as_str()],
            )?;
            recompute_alias_tally(tx, target.id.as_str(), now)?;
            tx.execute(
                "UPDATE regular_aliases SET display_alias = 'Merged #' || substr(id, 1, 8),
                        alias_key = 'merged:' || id, attendance_count = 0,
                        merged_into_id = ?2, updated_at = ?3
                 WHERE id = ?1",
                params![source.id.as_str(), target.id.as_str(), now],
            )?;
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "REGULAR_ALIAS_MERGED",
                Some("regular_alias"),
                Some(target.id.as_str()),
                None,
                &json!({
                    "source_id": source.id,
                    "moved_attendances": moved,
                })
                .to_string(),
            )?;
            let fresh = load_alias(tx, target.id.as_str())?;
            Ok(alias_view(&fresh))
        })
    }

    /// Counter check-in by alias id (B7, C13): the regular joins the roster and
    /// a 5-minute single-use pass QR is minted for phone binding - in ONE
    /// `BEGIN IMMEDIATE` transaction.
    ///
    /// `record_attendance` (the request flag) decides whether the regulars
    /// bookkeeping happens at all. When `false`, neither `regular_aliases` nor
    /// `regular_attendances` is inserted or incremented and no tally audit row is
    /// written - the player simply joins the roster. When `true`, the alias and
    /// its attendance row are written WITH the participant link in this same
    /// transaction, so any refusal (name taken, event full, elimination round)
    /// rolls back with zero orphan rows.
    pub fn counter_checkin(
        &self,
        regular_id: &str,
        tournament_id: &str,
        record_attendance: bool,
    ) -> Result<CounterCheckinOutcome, StoreError> {
        self.with_tx(|tx| {
            let alias = load_alias(tx, regular_id)?;
            if alias.merged_into_id.is_some() {
                return Err(StoreError::InvalidState(
                    "this regular was merged into another alias",
                ));
            }
            if alias.anonymized_at.is_some() {
                return Err(StoreError::InvalidState(
                    "this regular is anonymized and cannot check in again",
                ));
            }
            let display_name = alias.display_alias.clone();
            let now = self.now_ms();
            counter_checkin_in_tx(tx, Some(&alias), &display_name, tournament_id, record_attendance, now)
        })
    }

    /// Counter check-in by display name (the counter route's body). The alias is
    /// looked up by its normalized key and created only when attendance is being
    /// recorded; with `record_attendance = false` no alias row is ever written.
    pub fn counter_checkin_by_name(
        &self,
        tournament_id: &str,
        display_name: &str,
        record_attendance: bool,
    ) -> Result<CounterCheckinOutcome, StoreError> {
        let validated = validate_display_name(display_name)?;
        self.with_tx(|tx| {
            let alias_key = normalize_key(&validated.display_name);
            let alias = match find_alias_by_key(tx, &alias_key)? {
                Some(found) => {
                    if found.merged_into_id.is_some() {
                        return Err(StoreError::InvalidState(
                            "this regular was merged into another alias",
                        ));
                    }
                    Some(found)
                }
                None if record_attendance => {
                    // Find-or-create the alias (the tally route does the same).
                    let now = self.now_ms();
                    let id = new_id();
                    let inserted = tx.execute(
                        "INSERT INTO regular_aliases (id, display_alias, alias_key, first_seen_at, last_seen_at,
                                attendance_count, merged_into_id, anonymized_at, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?4, 0, NULL, NULL, ?4, ?4)",
                        params![id, validated.display_name, alias_key, now],
                    );
                    match inserted {
                        Ok(_) => {}
                        Err(err) if is_unique_violation(&err) => {
                            return Err(StoreError::NameTaken)
                        }
                        Err(err) => return Err(err.into()),
                    }
                    Some(load_alias(tx, &id)?)
                }
                None => None,
            };
            let now = self.now_ms();
            counter_checkin_in_tx(
                tx,
                alias.as_ref(),
                &validated.display_name,
                tournament_id,
                record_attendance,
                now,
            )
        })
    }

    /// Tournament retention window in days (B15; default 365, legal 30..=3650).
    pub fn get_tournament_retention_days(&self) -> Result<u32, StoreError> {
        self.with_tx(|tx| tournament_retention_days_in_tx(tx))
    }

    /// Set the tournament retention window; only 30..=3650 is legal (B15).
    pub fn set_tournament_retention_days(&self, days: u32) -> Result<(), StoreError> {
        if !(crate::ops::TOURNAMENT_RETENTION_DAYS_RANGE.0..=crate::ops::TOURNAMENT_RETENTION_DAYS_RANGE.1)
            .contains(&days)
        {
            return Err(StoreError::Validation {
                field: "tournament_retention_days",
                message: "tournament retention days must be between 30 and 3650".into(),
            });
        }
        self.with_tx(|tx| {
            let now = self.now_ms();
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![TOURNAMENT_RETENTION_KEY, days.to_string(), now],
            )?;
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "SETTINGS_UPDATED",
                Some("app_settings"),
                Some(TOURNAMENT_RETENTION_KEY),
                None,
                &json!({ "tournament_retention_days": days }).to_string(),
            )?;
            Ok(())
        })
    }

    /// Current regulars retention window in days (default 90).
    pub fn get_retention_days(&self) -> Result<u32, StoreError> {
        self.with_tx(|tx| {
            let raw: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = ?1",
                    [RETENTION_KEY],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(raw
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(DEFAULT_RETENTION_DAYS))
        })
    }

    /// Set the retention window; only 7 / 30 / 90 / 180 / 365 are legal.
    pub fn set_retention_days(&self, days: u32) -> Result<(), StoreError> {
        if !LEGAL_RETENTION_DAYS.contains(&days) {
            return Err(StoreError::Validation {
                field: "retention_days",
                message: "retention days must be one of 7, 30, 90, 180, 365".into(),
            });
        }
        self.with_tx(|tx| {
            let now = self.now_ms();
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![RETENTION_KEY, days.to_string(), now],
            )?;
            audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "SETTINGS_UPDATED",
                Some("app_settings"),
                Some(RETENTION_KEY),
                None,
                &json!({ "retention_days": days }).to_string(),
            )?;
            Ok(())
        })
    }

    /// One-click Forget: replaces the alias (and every linked participant in
    /// historical tournaments) with a monotonic "Anonymous Player #N". Ids,
    /// seeds, seats, results and standings are untouched, the audit detail
    /// carries only ids and the new label, and the WAL is truncated afterwards
    /// so the old alias string does not linger in the WAL file.
    pub fn forget_regular(&self, regular_id: &str) -> Result<String, StoreError> {
        Ok(self.forget_regular_with_count(regular_id)?.label)
    }

    /// Forget with the count of participants actually renamed (the HTTP layer
    /// echoes it as participants_anonymized; 0 when already forgotten).
    pub fn forget_regular_with_count(
        &self,
        regular_id: &str,
    ) -> Result<ForgetRegularOutcome, StoreError> {
        let outcome = self.with_tx(|tx| {
            let now = self.now_ms();
            forget_regular_in_tx(tx, regular_id, now)
        })?;
        self.wal_checkpoint_truncate()?;
        Ok(outcome)
    }
}

/// Transaction body shared by forget_regular / forget_regular_with_count.
/// Returns (label, participants actually renamed).
pub(crate) fn forget_regular_in_tx(
    tx: &Transaction,
    regular_id: &str,
    now: i64,
) -> Result<ForgetRegularOutcome, StoreError> {
    {
            let alias = load_alias(tx, regular_id)?;
            if alias.anonymized_at.is_some() {
                // Already forgotten: idempotent, no new counter allocation.
                return Ok(ForgetRegularOutcome {
                    label: alias.display_alias,
                    participants_anonymized: 0,
                    tournament_ids: Vec::new(),
                });
            }
            let label = next_anon_label(tx, now)?;
            let ordinal = label.rsplit('#').next().unwrap_or("0").to_string();
            let alias_key = format!("anon:{ordinal}");
            tx.execute(
                "UPDATE regular_aliases SET display_alias = ?2, alias_key = ?3,
                        anonymized_at = ?4, updated_at = ?4
                 WHERE id = ?1",
                params![alias.id.as_str(), label.as_str(), alias_key.as_str(), now],
            )?;
            // Linked historical participants are renamed in place; ids, seeds,
            // match graph and results stay exactly as they are.
            let mut stmt = tx.prepare(
                "SELECT DISTINCT participant_id FROM regular_attendances
                 WHERE alias_id = ?1 AND participant_id IS NOT NULL",
            )?;
            let linked = stmt
                .query_map([alias.id.as_str()], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let name_key = normalize_key(&label);
            let mut renamed: u64 = 0;
            for pid in &linked {
                renamed += tx.execute(
                    "UPDATE participants SET display_name = ?2, name_key = ?3, anonymized_at = ?4
                     WHERE id = ?1 AND anonymized_at IS NULL",
                    params![pid, label.as_str(), name_key.as_str(), now],
                )? as u64;
            }
            // Every affected tournament re-fetches the anonymous name: bump the
            // revision of EACH touched event exactly once (B6 - completed events
            // too, since their public roster changed).
            let mut stmt = tx.prepare(
                "SELECT DISTINCT tournament_id FROM regular_attendances WHERE alias_id = ?1
                 ORDER BY tournament_id ASC",
            )?;
            let tournaments = stmt
                .query_map([alias.id.as_str()], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            for tid in &tournaments {
                tx.execute(
                    "UPDATE tournaments SET revision = revision + 1, updated_at = ?2
                     WHERE id = ?1",
                    params![tid, now],
                )?;
            }
            for tid in &tournaments {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT participant_id FROM regular_attendances
                     WHERE alias_id = ?1 AND tournament_id = ?2 AND participant_id IS NOT NULL",
                )?;
                let renamed_here: Vec<String> = stmt
                    .query_map(params![alias.id.as_str(), tid.as_str()], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                audit(
                    tx,
                    Some(tid.as_str()),
                    now,
                    "ORGANIZER",
                    "REGULAR_FORGOTTEN",
                    Some("regular_alias"),
                    Some(alias.id.as_str()),
                    None,
                    &json!({
                        "participant_ids": renamed_here,
                        "anon_label": label,
                    })
                    .to_string(),
                )?;
            }
            if tournaments.is_empty() {
                // Alias never touched an event: one global audit row.
                audit(
                    tx,
                    None,
                    now,
                    "ORGANIZER",
                    "REGULAR_FORGOTTEN",
                    Some("regular_alias"),
                    Some(alias.id.as_str()),
                    None,
                    &json!({
                        "participant_ids": linked,
                        "anon_label": label,
                    })
                    .to_string(),
                )?;
            }
            Ok(ForgetRegularOutcome {
                label,
                participants_anonymized: renamed,
                tournament_ids: tournaments,
            })
    }
}

/// Shared transaction body of both counter check-in entry points (B7). Runs in
/// the caller's ONE `BEGIN IMMEDIATE` transaction: the roster row (always
/// ACTIVE, B1), the regulars bookkeeping (ONLY when `record_attendance`) and
/// the single-use pass - so any refusal rolls back with zero orphan rows.
fn counter_checkin_in_tx(
    tx: &Transaction,
    alias: Option<&AliasRow>,
    display_name: &str,
    tournament_id: &str,
    record_attendance: bool,
    now: i64,
) -> Result<CounterCheckinOutcome, StoreError> {
    let t = load_tournament_row(tx, tournament_id)?;
    if t.state == "COMPLETED" {
        return Err(StoreError::InvalidState("tournament is completed"));
    }
    if t.state == "IN_PROGRESS" {
        let stage: Option<String> = tx
            .query_row(
                "SELECT stage FROM rounds WHERE tournament_id = ?1 AND status = 'ACTIVE'
                 ORDER BY number DESC LIMIT 1",
                [tournament_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(stage) = stage {
            if stage != "SWISS" {
                return Err(StoreError::InvalidState(
                    "counter check-in is only possible during Swiss rounds",
                ));
            }
        }
    }
    // An alias already linked to a participant of this tournament re-uses that
    // roster row (no second row, no NAME_TAKEN).
    let linked: Option<String> = match alias {
        Some(alias) => tx
            .query_row(
                "SELECT participant_id FROM regular_attendances
                 WHERE alias_id = ?1 AND tournament_id = ?2 AND participant_id IS NOT NULL",
                params![alias.id.as_str(), tournament_id],
                |r| r.get(0),
            )
            .optional()?,
        None => None,
    };
    let participant_id = match linked {
        Some(pid) => pid,
        None => {
            let live_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM participants
                 WHERE tournament_id = ?1 AND status IN ('REGISTERED', 'ACTIVE')",
                [tournament_id],
                |r| r.get(0),
            )?;
            if live_count as u32 >= t.max_participants {
                return Err(StoreError::TournamentFull);
            }
            let seed: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seed), 0) + 1 FROM participants WHERE tournament_id = ?1",
                [tournament_id],
                |r| r.get(0),
            )?;
            let id = new_id();
            let entry_round = if t.state == "LOBBY" { 1 } else { t.current_round + 1 };
            let name_key = normalize_key(display_name);
            let inserted = tx.execute(
                "INSERT INTO participants (id, tournament_id, display_name, name_key, seed, status, entry_round, joined_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ACTIVE', ?6, ?7)",
                params![id, tournament_id, display_name, name_key, seed, entry_round as i64, now],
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
                &json!({ "counter_checkin": true }).to_string(),
            )?;
            bump_revision(tx, tournament_id, now)?;
            id
        }
    };
    // Regulars bookkeeping happens only when the organizer asked for it (B7);
    // the attendance row carries the participant link (B6).
    if let Some(alias) = alias.filter(|_| record_attendance) {
        tx.execute(
            "INSERT INTO regular_attendances (alias_id, tournament_id, participant_id, checked_in_at, source)
             VALUES (?1, ?2, ?3, ?4, 'COUNTER_ADD')
             ON CONFLICT(alias_id, tournament_id)
             DO UPDATE SET participant_id = excluded.participant_id",
            params![alias.id.as_str(), tournament_id, participant_id.as_str(), now],
        )?;
        recompute_alias_tally(tx, alias.id.as_str(), now)?;
        audit(
            tx,
            Some(tournament_id),
            now,
            "ORGANIZER",
            "REGULAR_TALLY_RECORDED",
            Some("regular_alias"),
            Some(alias.id.as_str()),
            None,
            &json!({ "source": "COUNTER_ADD", "participant_id": participant_id }).to_string(),
        )?;
    }
    let code = mint_recovery_token_tx(tx, tournament_id, participant_id.as_str(), now)?;
    let participant = load_participant_row(
        tx,
        tournament_id,
        &hb_core::domain::ParticipantId::new(participant_id),
    )?;
    Ok(CounterCheckinOutcome {
        participant: participant_view(&participant),
        pass_code: code,
    })
}
