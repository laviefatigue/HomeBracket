//! hb-store security suite (spec-homebracket.md Unified Test Registry, row
//! "hb-store/tests/security.rs"). Raw SQL (dev-dependency rusqlite) is used only
//! to inspect rows and to inject faults that would be impossible to provoke
//! through the public API.

use std::sync::Arc;

use hb_core::domain::{Format, MatchStatus, ParticipantId, TournamentStatus};
use hb_core::dto::TournamentSnapshot;
use hb_store::{CreateTournamentParams, Store, StoreError};

fn file() -> (tempfile::TempDir, Store, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("homebracket.db");
    let store = Store::open(&db).expect("file store");
    (dir, store, db)
}

fn raw(db: &std::path::Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(db).expect("raw connection");
    conn.busy_timeout(std::time::Duration::from_millis(5000)).unwrap();
    conn
}

fn swiss(store: &Store, name: &str, rounds: u32) -> String {
    store
        .create_tournament(CreateTournamentParams { name: name.into(), round_count: Some(rounds), ..Default::default() })
        .unwrap()
        .id
}

fn single_elim(store: &Store, name: &str) -> String {
    store
        .create_tournament(CreateTournamentParams {
            name: name.into(),
            format: Some(Format::SingleElimination),
            ..Default::default()
        })
        .unwrap()
        .id
}

struct Player {
    id: ParticipantId,
    token: String,
}

fn join(store: &Store, tid: &str, name: &str) -> Player {
    let out = store.join_tournament(tid, name).expect("join");
    Player { id: ParticipantId::new(out.participant.id), token: out.session_token }
}

/// Four players (seeds 1..4) in a two-round Swiss, started.
fn started_four(store: &Store) -> (String, Vec<Player>) {
    let tid = swiss(store, "Friday Four", 2);
    let players = vec![join(store, &tid, "Alpha"), join(store, &tid, "Beta"), join(store, &tid, "Gamma"), join(store, &tid, "Delta")];
    store.start_tournament(&tid, None).expect("start");
    (tid, players)
}

fn start(store: &Store, tid: &str) {
    store.start_tournament(tid, None).expect("start");
}

fn snapshot(store: &Store, tid: &str) -> TournamentSnapshot {
    store.get_snapshot(tid, None).expect("snapshot")
}

fn match_of<'a>(snap: &'a TournamentSnapshot, mid: &str) -> &'a hb_core::dto::MatchView {
    snap.rounds.iter().flat_map(|r| r.matches.iter()).find(|m| m.id == mid).expect("match present")
}

fn round<'a>(snap: &'a TournamentSnapshot, number: u32) -> &'a hb_core::dto::RoundView {
    snap.rounds.iter().find(|r| r.number == number).expect("round present")
}

fn open_matches(snap: &TournamentSnapshot, number: u32) -> Vec<String> {
    round(snap, number).matches.iter().filter(|m| m.status == MatchStatus::Open).map(|m| m.id.clone()).collect()
}

fn seats(snap: &TournamentSnapshot, mid: &str) -> Vec<ParticipantId> {
    match_of(snap, mid).seats.iter().map(|s| ParticipantId::new(s.participant_id.clone())).collect()
}

fn audit(store: &Store, tid: &str) -> Vec<hb_core::dto::AuditEventView> {
    store.list_audit_events(tid).expect("audit events")
}

fn revision(store: &Store, tid: &str) -> u64 {
    store.get_tournament(tid).unwrap().revision
}

fn agree(store: &Store, tid: &str, mid: &str, snap: &TournamentSnapshot) {
    let s = seats(snap, mid);
    store.submit_match_result(tid, mid, &s[0], &s[0], None).expect("vote");
    store.submit_match_result(tid, mid, &s[1], &s[0], None).expect("agree");
}

/// Drive a 2-player single elimination to its conclusion through real reports.
fn conclude_two_player_knockout(store: &Store) -> (String, Vec<Player>) {
    let tid = single_elim(store, "Knockout");
    let players = vec![join(store, &tid, "Red"), join(store, &tid, "Blue")];
    start(store, &tid);
    let snap = snapshot(store, &tid);
    let final_match = snap.rounds[0].matches[0].id.clone();
    agree(store, &tid, &final_match, &snap);
    (tid, players)
}


// ---------------------------------------------------------------------------
// PG1 - the privacy schema allow-list is exact (any new column fails here)
// ---------------------------------------------------------------------------

const ALLOWLIST: &[(&str, &[&str])] = &[
    ("admin_sessions", &["created_at", "expires_at", "id", "last_seen_at", "revoked_at", "token_hash"]),
    ("app_settings", &["key", "updated_at", "value"]),
    ("audit_events", &["action", "actor_type", "detail_json", "id", "occurred_at", "reason", "target_id", "target_kind", "tournament_id"]),
    ("match_seats", &["match_id", "participant_id", "slot", "tournament_id"]),
    ("matches", &["completed_at", "created_at", "id", "match_index", "next_match_id", "next_slot", "resolved_by", "round_id", "round_number", "status", "table_number", "tournament_id", "updated_at", "winner_id"]),
    ("participant_sessions", &["created_at", "expires_at", "id", "last_seen_at", "participant_id", "revoked_at", "token_hash", "tournament_id"]),
    ("participants", &["anonymized_at", "display_name", "dropped_at", "entry_round", "id", "joined_at", "name_key", "seed", "status", "tournament_id"]),
    ("presets", &["created_at", "format", "id", "name", "series_tag", "swiss_rounds", "tables_count", "top_cut_size", "updated_at"]),
    ("recovery_tokens", &["created_at", "expires_at", "id", "participant_id", "redeemed_at", "token_hash", "tournament_id"]),
    ("regular_aliases", &["alias_key", "anonymized_at", "attendance_count", "created_at", "display_alias", "first_seen_at", "id", "last_seen_at", "merged_into_id", "updated_at"]),
    ("regular_attendances", &["alias_id", "checked_in_at", "id", "participant_id", "source", "tournament_id"]),
    ("result_submissions", &["id", "match_id", "outcome", "participant_id", "submitted_at", "tournament_id"]),
    ("rounds", &["completed_at", "created_at", "forced_rematch", "id", "number", "stage", "status", "tournament_id"]),
    ("tournaments", &["archived_at", "completed_at", "created_at", "credential_purged_at", "current_round", "format", "id", "max_participants", "name", "preset_id", "registration_open", "revision", "round_count", "seed", "series_tag", "started_at", "state", "tables_count", "top_cut_size", "updated_at"]),
];

#[test]
fn privacy_schema_allowlist_is_exact() {
    let (_dir, _store, db) = file();
    let conn = raw(&db);
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'schema_migrations' ORDER BY name")
        .unwrap();
    let tables: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    let mut expected: Vec<&str> = ALLOWLIST.iter().map(|(t, _)| *t).collect();
    expected.sort_unstable();
    assert_eq!(tables, expected, "the table set is exactly the allow-list");
    for (table, allowed) in ALLOWLIST {
        let mut columns: Vec<String> = columns(&conn, table);
        columns.sort();
        let mut allowed: Vec<String> = allowed.iter().map(|c| c.to_string()).collect();
        allowed.sort();
        assert_eq!(columns, allowed, "columns of {table} are exactly the allow-list");
    }
}

fn columns(conn: &rusqlite::Connection, table: &str) -> Vec<String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
    stmt.query_map([], |r| r.get::<_, String>(1)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

// ---------------------------------------------------------------------------
// PG9 - regulars carry no browser identifiers
// ---------------------------------------------------------------------------

#[test]
fn regulars_has_no_browser_identifiers() {
    let (_dir, store, db) = file();
    let tid = swiss(&store, "Regulars", 2);
    let p = join(&store, &tid, "Dice Goblin");
    store.record_attendance("Dice Goblin", &tid, Some(p.id.as_str())).unwrap();
    store.counter_checkin_by_name(&tid, "Dice Goblin", true).unwrap();
    let conn = raw(&db);
    for table in ["regular_aliases", "regular_attendances"] {
        let cols = columns(&conn, table);
        for column in &cols {
            let tokens: Vec<String> = column.to_lowercase().split('_').map(str::to_string).collect();
            for banned in ["cookie", "token", "session", "ip", "device", "agent", "fingerprint", "ua", "browser", "hash", "localstorage", "email", "phone"] {
                assert!(!tokens.iter().any(|t| t == banned), "PG9/C2: {table}.{column} is a browser / direct identifier");
            }
        }
    }
    // The rows themselves store a display alias, an organizer key and a roster link only.
    let (alias, key, pid): (String, String, Option<String>) = conn
        .query_row("SELECT ra.display_alias, ra.alias_key, att.participant_id FROM regular_aliases ra JOIN regular_attendances att ON att.alias_id = ra.id", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    assert_eq!(alias, "Dice Goblin");
    assert_eq!(key, "dice goblin");
    assert_eq!(pid.as_deref(), Some(p.id.as_str()), "B6: the attendance row is linked to the roster participant");
}

// ---------------------------------------------------------------------------
// PG10 - merge combines tallies and audits
// ---------------------------------------------------------------------------

#[test]
fn regular_alias_merge_combines_counts_and_audits() {
    let (_dir, store, db) = file();
    let (t1, t2, t3) = (swiss(&store, "One", 2), swiss(&store, "Two", 2), swiss(&store, "Three", 2));
    let goblin = store.record_attendance("Dice Goblin", &t1, None).unwrap();
    store.record_attendance("Dice Goblin", &t2, None).unwrap();
    let short = store.record_attendance("Goblin", &t3, None).unwrap();
    assert_eq!(store.list_regulars().unwrap().iter().find(|a| a.id == goblin.id).unwrap().attendance_count, 2);

    let target = store.merge_regulars(&short.id, &goblin.id).expect("merge");
    assert_eq!(target.id, goblin.id);
    assert_eq!(target.attendance_count, 3, "2 + 1 attendances combined");
    let merged = store.list_regulars().unwrap().into_iter().find(|a| a.id == short.id).unwrap();
    assert_eq!(merged.merged_into_id.as_deref(), Some(goblin.id.as_str()), "source is a tombstone");
    assert_eq!(merged.attendance_count, 0);
    assert!(merged.display_alias.starts_with("Merged #"));
    // A tombstone can never accrue again.
    assert!(matches!(store.counter_checkin(&short.id, &t1, true), Err(StoreError::InvalidState(_))));
    // The merge is audited (global row: it spans events) with the moved count.
    let conn = raw(&db);
    let detail: String = conn
        .query_row("SELECT detail_json FROM audit_events WHERE action = 'REGULAR_ALIAS_MERGED'", [], |r| r.get(0))
        .unwrap();
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["moved_attendances"], 1);
    assert_eq!(detail["source_id"], short.id.as_str());
}

// ---------------------------------------------------------------------------
// PG11 - anonymize replaces the alias everywhere and keeps the bracket
// ---------------------------------------------------------------------------

#[test]
fn anonymize_replaces_alias_everywhere_and_preserves_bracket() {
    let (_dir, store, db) = file();
    let (tid, players) = started_four(&store);
    let alias = store.record_attendance("Alpha", &tid, Some(players[0].id.as_str())).unwrap();
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    agree(&store, &tid, &m0, &snap);
    let before = snapshot(&store, &tid);

    let outcome = store.forget_regular_with_count(&alias.id).expect("forget");
    assert_eq!(outcome.participants_anonymized, 1);
    assert_eq!(outcome.tournament_ids, vec![tid.clone()], "B6: the affected tournament is reported");
    assert_eq!(revision(&store, &tid), before.tournament.revision + 1, "the live roster re-fetches once");

    let after = snapshot(&store, &tid);
    let renamed = after.participants.iter().find(|p| p.id == players[0].id.as_str()).unwrap();
    assert_eq!(renamed.display_name, outcome.label);
    assert!(renamed.display_name.starts_with("Anonymous Player #"));
    // Ids, seeds, status, entry rounds and the whole match graph are untouched.
    for (a, b) in before.participants.iter().zip(after.participants.iter()) {
        assert_eq!((a.id.as_str(), a.seed, a.status, a.entry_round), (b.id.as_str(), b.seed, b.status, b.entry_round));
    }
    assert_eq!(serde_json::to_value(&before.rounds).unwrap(), serde_json::to_value(&after.rounds).unwrap(), "the bracket is byte-identical");
    assert_eq!(before.standings.iter().map(|s| (s.rank, s.participant_id.as_str(), s.match_points)).collect::<Vec<_>>(), after.standings.iter().map(|s| (s.rank, s.participant_id.as_str(), s.match_points)).collect::<Vec<_>>());
    // The alias string is gone from every roster and regulars surface.
    let conn = raw(&db);
    for (table, column) in [("participants", "display_name"), ("participants", "name_key"), ("regular_aliases", "display_alias"), ("regular_aliases", "alias_key")] {
        let hits: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE lower({column}) LIKE '%lpha%'"), [], |r| r.get(0)).unwrap();
        assert_eq!(hits, 0, "{table}.{column} still carries the old alias");
    }
    let list = store.list_regulars().unwrap();
    let anonymous = list.iter().find(|a| a.id == alias.id).unwrap();
    assert_eq!(anonymous.display_alias, outcome.label);
    assert!(anonymous.anonymized_at.is_some());
    assert!(audit(&store, &tid).iter().any(|e| e.action == "REGULAR_FORGOTTEN"));
}

// ---------------------------------------------------------------------------
// PG12 - regulars retention: default 90 days, configurable, anonymize never delete
// ---------------------------------------------------------------------------

#[test]
fn regulars_retention_sweep_default_90_days_and_configurable() {
    let (dir, store, _db) = file();
    assert_eq!(store.get_retention_days().unwrap(), 90, "default 90");
    let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
    store.set_clock(Box::new({
        let now = Arc::clone(&now);
        move || now.load(std::sync::atomic::Ordering::SeqCst)
    }));
    let tid = swiss(&store, "Retention", 2);
    let alias = store.record_attendance("Fading Regular", &tid, None).unwrap();
    let day = 86_400_000_i64;
    // Day 89 under the default window: nothing happens.
    now.fetch_add(89 * day, std::sync::atomic::Ordering::SeqCst);
    let report = store.run_retention_sweeps().unwrap();
    assert_eq!(report.regular_aliases_anonymized, 0);
    assert!(store.list_regulars().unwrap().iter().find(|a| a.id == alias.id).unwrap().anonymized_at.is_none());
    // Day 90: the alias is exactly at the cutoff (last_seen < now - 90d is still false at exactly 90d).
    now.fetch_add(1 * day, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(store.run_retention_sweeps().unwrap().regular_aliases_anonymized, 0);
    // One millisecond past the window it is anonymized - never deleted.
    now.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let report = store.run_retention_sweeps().unwrap();
    assert_eq!(report.regular_aliases_anonymized, 1);
    let swept = store.list_regulars().unwrap().into_iter().find(|a| a.id == alias.id).expect("never auto-deleted");
    assert!(swept.anonymized_at.is_some());
    assert!(swept.display_alias.starts_with("Anonymous Player #"));
    // Configurable: 7 days for a fresh alias.
    store.set_retention_days(7).unwrap();
    assert_eq!(store.get_retention_days().unwrap(), 7);
    let fresh = store.record_attendance("Weekly Regular", &tid, None).unwrap();
    now.fetch_add(7 * day + 1, std::sync::atomic::Ordering::SeqCst);
    let report = store.run_retention_sweeps().unwrap();
    assert_eq!(report.regular_aliases_anonymized, 1);
    assert!(store.list_regulars().unwrap().iter().find(|a| a.id == fresh.id).unwrap().anonymized_at.is_some());
    assert!(report.anything_purged());
    let conn = raw(&dir.path().join("homebracket.db"));
    let sweeps: Vec<(String, i64)> = conn
        .prepare("SELECT detail_json, 1 FROM audit_events WHERE action = 'REGULAR_RETENTION_SWEEP'")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(sweeps.len(), 2, "one REGULAR_RETENTION_SWEEP row per sweep that anonymized rows");
    let detail: serde_json::Value = serde_json::from_str(&sweeps.last().unwrap().0).unwrap();
    assert_eq!(detail["aliases_anonymized"], 1);
    assert_eq!(detail["retention_days"], 7, "the configured window is recorded");
}

// ---------------------------------------------------------------------------
// PG13 - completed event retention sweep + hard delete
// ---------------------------------------------------------------------------

#[test]
fn event_retention_sweep_and_hard_delete() {
    let (_dir, store, db) = file();
    let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
    store.set_clock(Box::new({
        let now = Arc::clone(&now);
        move || now.load(std::sync::atomic::Ordering::SeqCst)
    }));
    assert_eq!(store.get_tournament_retention_days().unwrap(), 365, "default 365");
    store.set_tournament_retention_days(30).unwrap();
    assert!(matches!(store.set_tournament_retention_days(29), Err(StoreError::Validation { .. })));
    assert!(matches!(store.set_tournament_retention_days(3651), Err(StoreError::Validation { .. })));
    store.set_tournament_retention_days(3650).unwrap();
    store.set_tournament_retention_days(30).unwrap();

    let (old, _) = conclude_two_player_knockout(&store);
    store.pin_tv(&old).unwrap();
    let day = 86_400_000_i64;
    now.fetch_add(31 * day, std::sync::atomic::Ordering::SeqCst);
    let (recent, recent_players) = conclude_two_player_knockout(&store);
    let counts_before = store.credential_counts(&recent).unwrap();
    assert_eq!(counts_before.participant_sessions, 0);

    let report = store.run_retention_sweeps().unwrap();
    assert_eq!(report.tournaments_deleted, 1, "only the event past its window");
    assert_eq!(report.expired_admin_sessions + report.expired_participant_sessions + report.expired_recovery_tokens, 0, "conclusions already purged");
    assert!(report.anything_purged());
    // Hard delete: the old event and every dependent row are gone; the TV pin cleared.
    assert!(matches!(store.get_tournament(&old), Err(StoreError::NotFound { .. })));
    assert!(store.get_tv_pinned().unwrap().is_none(), "a pin to a deleted event is cleared");
    let conn = raw(&db);
    let dependents: i64 = conn
        .query_row("SELECT (SELECT COUNT(*) FROM participants WHERE tournament_id = ?1) + (SELECT COUNT(*) FROM matches WHERE tournament_id = ?1) + (SELECT COUNT(*) FROM audit_events WHERE tournament_id = ?1)", [&old], |r| r.get(0))
        .unwrap();
    assert_eq!(dependents, 0, "cascade removed every dependent row");
    let deletion = global_audit_rows(&conn).into_iter().find(|e| e == "TOURNAMENT_DELETED").expect("deletion audited globally");
    assert_eq!(deletion, "TOURNAMENT_DELETED");
    // The recent event survives intact.
    let summary = store.get_tournament(&recent).unwrap();
    assert_eq!(summary.state, TournamentStatus::Completed);
    assert_eq!(snapshot(&store, &recent).participants.len(), recent_players.len());
}

fn global_audit_rows(conn: &rusqlite::Connection) -> Vec<String> {
    let mut stmt = conn.prepare("SELECT action FROM audit_events WHERE tournament_id IS NULL").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

// ---------------------------------------------------------------------------
// PG14 / PG19 - export carries every subject field and zero credentials
// ---------------------------------------------------------------------------

#[test]
fn export_contains_all_subject_fields_and_no_credentials() {
    let (_dir, store, db) = file();
    let (tid, players) = started_four(&store);
    let alias = store.record_attendance("Alpha", &tid, Some(players[0].id.as_str())).unwrap();
    let code = store.mint_recovery_token(&tid, &players[1].id).unwrap();
    store.set_admin_passcode("export-passcode-1").unwrap();
    let admin = store.create_admin_session("export-passcode-1").unwrap();
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    store.submit_match_result(&tid, &m0, &s[0], &s[0], None).unwrap();
    store.rename_participant(&tid, &players[2].id, "Gamma Ray").unwrap();

    let export = store.export_tournament_json(&tid).unwrap();
    let text = export.to_string();
    assert_eq!(export["export_version"], "1.0");
    assert_eq!(export["security_credentials_excluded"], true);
    assert!(export["generated_at"].is_string());
    for key in ["id", "name", "series_tag", "format", "state", "created_at", "completed_at"] {
        assert!(export["tournament"].get(key).is_some(), "tournament.{key}");
    }
    let participants = export["participants"].as_array().unwrap();
    assert_eq!(participants.len(), 4);
    for p in participants {
        for key in ["id", "display_name", "seed", "status", "entry_round", "joined_at", "dropped_at", "matches", "submissions"] {
            assert!(p.get(key).is_some(), "participant.{key} is a subject field and must be exported");
        }
    }
    assert!(export.get("regulars_links").is_some());
    let events = export["audit_events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["action"] == "PARTICIPANT_RENAMED" && e.get("reason").is_some()));
    for key in ["occurred_at", "actor_type", "action", "target_kind", "target_id", "reason"] {
        assert!(events[0].get(key).is_some(), "audit_events.{key}");
    }
    // Timestamps are ISO-8601 in exports (spec 07 section 5.1).
    assert!(export["tournament"]["created_at"].as_str().unwrap().contains('T'));
    // Zero credentials: no live hash, raw token or code appears anywhere.
    let conn = raw(&db);
    let mut secrets: Vec<String> = vec![admin.clone(), code.clone(), players[0].token.clone()];
    for (sql, _) in [
        ("SELECT token_hash FROM participant_sessions", ()),
        ("SELECT token_hash FROM recovery_tokens", ()),
        ("SELECT token_hash FROM admin_sessions", ()),
        ("SELECT value FROM app_settings WHERE key = 'admin_passcode_hash'", ()),
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        secrets.extend(stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap());
    }
    assert!(secrets.len() >= 7);
    for secret in &secrets {
        assert!(!text.contains(secret.as_str()), "a credential leaked into the export");
    }
    for forbidden in ["token_hash", "passcode_hash", "session_token", "raw_token", "alias_key", "name_key", "settings_json"] {
        assert!(!text.contains(forbidden), "key {forbidden} must never be exported");
    }
    let _ = alias;
    let csv = store.export_tournament_csv(&tid).unwrap();
    for secret in &secrets {
        assert!(!csv.contains(secret.as_str()), "a credential leaked into the CSV export");
    }
}