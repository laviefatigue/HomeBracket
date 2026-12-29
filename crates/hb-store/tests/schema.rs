//! hb-store schema suite (spec-homebracket.md Unified Test Registry, row
//! "hb-store/tests/schema.rs"): checksum-verified migrations, C1/C3/C8 schema
//! rulings, the C4 partial unique index, the seat and submission triggers, the
//! single-elimination tree, foreign keys and the WAL PRAGMAs.
//!
//! Raw SQL lives in these tests ONLY (dev-dependency rusqlite): it is how the
//! schema's own CHECK constraints and triggers are proven, exactly as the
//! hb-server privacy suite opens the file to prove empty credential tables.

use hb_core::domain::{MatchStatus, ParticipantId, RoundStatus, TournamentStatus};
use hb_core::dto::TournamentSnapshot;
use hb_store::{CreateTournamentParams, Store, StoreError};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

const MIGRATION_SQL: &str = include_str!("../migrations/0001_init.sql");
const UUID_A: &str = "01900000-0000-7000-8000-00000000000a";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn file_store() -> (tempfile::TempDir, Store, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("data").join("homebracket.db");
    let store = Store::open(&db).expect("open (parent directory auto-created, B16)");
    assert!(db.exists(), "the database file exists after open");
    (dir, store, db)
}

fn raw(db: &std::path::Path) -> Connection {
    let conn = Connection::open(db).expect("raw connection");
    conn.busy_timeout(std::time::Duration::from_millis(5000)).unwrap();
    conn
}

fn domain_tables(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'schema_migrations' ORDER BY name")
        .unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
    let mut names: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    names.sort();
    names
}

fn schema_sql(conn: &Connection) -> String {
    let mut stmt = conn.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL").unwrap();
    stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap().join("\n")
}

fn is_constraint_error(err: &rusqlite::Error) -> bool {
    matches!(err, rusqlite::Error::SqliteFailure(ffi, _) if ffi.code == rusqlite::ffi::ErrorCode::ConstraintViolation)
}

fn create_swiss(store: &Store, rounds: u32) -> String {
    store
        .create_tournament(CreateTournamentParams {
            name: "Schema Night".into(),
            round_count: Some(rounds),
            ..Default::default()
        })
        .unwrap()
        .id
}

fn create_single_elim(store: &Store) -> String {
    store
        .create_tournament(CreateTournamentParams {
            name: "Knockout".into(),
            format: Some(hb_core::domain::Format::SingleElimination),
            ..Default::default()
        })
        .unwrap()
        .id
}

fn join(store: &Store, tid: &str, name: &str) -> ParticipantId {
    ParticipantId::new(store.join_tournament(tid, name).expect("join").participant.id)
}

fn start(store: &Store, tid: &str) {
    store.start_tournament(tid, None).expect("start");
}

fn open_matches(snap: &TournamentSnapshot, round_number: u32) -> Vec<String> {
    snap.rounds.iter().find(|r| r.number == round_number).expect("round").matches.iter()
        .filter(|m| m.status == MatchStatus::Open).map(|m| m.id.clone()).collect()
}

fn seats_of(snap: &TournamentSnapshot, mid: &str) -> Vec<ParticipantId> {
    for round in &snap.rounds {
        for m in &round.matches {
            if m.id == mid {
                return m.seats.iter().map(|s| ParticipantId::new(s.participant_id.clone())).collect();
            }
        }
    }
    panic!("match {mid} missing")
}

// ---------------------------------------------------------------------------
// Migrations
// ---------------------------------------------------------------------------

#[test]
fn migrations_apply_from_empty_and_checksum_is_verified() {
    let (_dir, store, db) = file_store();
    let conn = raw(&db);
    let (version, name, checksum, applied_at): (i64, String, String, i64) = conn
        .query_row("SELECT version, name, checksum, applied_at FROM schema_migrations", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap();
    assert_eq!(version, 1);
    assert_eq!(name, "0001_init.sql");
    // The recorded checksum IS the SHA-256 of the embedded migration bytes.
    let expected = hex::encode(Sha256::digest(MIGRATION_SQL.as_bytes()));
    assert_eq!(checksum, expected, "checksum is sha256 of the applied SQL");
    // Exactly the 14 domain tables the migration owns.
    let tables = domain_tables(&conn);
    let mut expected_tables: Vec<String> = [
        "admin_sessions", "app_settings", "audit_events", "match_seats", "matches", "participant_sessions",
        "participants", "presets", "recovery_tokens", "regular_aliases", "regular_attendances",
        "result_submissions", "rounds", "tournaments",
    ].iter().map(|s| s.to_string()).collect();
    expected_tables.sort();
    assert_eq!(tables, expected_tables);
    // Re-opening verifies the checksum and does NOT re-apply (applied_at stable, one row).
    drop(conn);
    drop(store);
    let store_again = Store::open(&db).expect("reopen verifies the checksum");
    let conn = raw(&db);
    let (count, applied_again): (i64, i64) = conn
        .query_row("SELECT COUNT(*), MAX(applied_at) FROM schema_migrations", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(applied_again, applied_at);
    assert_eq!(store_again.pragma("user_version").unwrap(), "0");
}

#[test]
fn migration_tamper_refuses_startup() {
    let (_dir, store, db) = file_store();
    drop(store);
    let conn = raw(&db);
    conn.execute("UPDATE schema_migrations SET checksum = ?1 WHERE version = 1", ["0".repeat(64)]).unwrap();
    drop(conn);
    match Store::open(&db) {
        Err(StoreError::MigrationTamper { version, expected, actual }) => {
            assert_eq!(version, 1);
            assert_eq!(actual, "0".repeat(64));
            assert_eq!(expected, hex::encode(Sha256::digest(MIGRATION_SQL.as_bytes())));
        }
        Ok(_) => panic!("a tampered migration must refuse startup, but the store opened"),
        Err(other) => panic!("a tampered migration must refuse with MigrationTamper, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// C1 / C3 / C8 schema rulings + generic constraints
// ---------------------------------------------------------------------------

#[test]
fn schema_state_enums_match_canonical_names() {
    let (_dir, _store, db) = file_store();
    let sql = schema_sql(&raw(&db));
    // C3: tournament / round / match / resolver / participant enums, letter for letter.
    for canonical in [
        "state IN ('LOBBY', 'IN_PROGRESS', 'COMPLETED')",
        "stage IN ('SWISS', 'TOP_CUT', 'ELIMINATION')",
        "status IN ('SCHEDULED', 'ACTIVE', 'COMPLETED')",
        "status IN ('SCHEDULED', 'OPEN', 'PENDING_CONFIRM', 'DISPUTED',",
        "'CONFIRMED', 'BYE', 'VOIDED')",
        "resolved_by IN ('DUAL_CONFIRM', 'ADMIN_OVERRIDE', 'BYE')",
        "status IN ('REGISTERED', 'ACTIVE', 'DROPPED')",
        "outcome IN ('WIN', 'LOSS')",
        "format IN ('SWISS_TOP_CUT', 'SINGLE_ELIMINATION')",
    ] {
        assert!(sql.contains(canonical), "schema must carry the canonical CHECK {canonical:?}");
    }
    // Retired 02/04/05 names exist nowhere in the schema.
    for retired in ["'PLAYOFF'", "'AWAITING_CONFIRM'", "'ADMIN_FORFEIT'", "'ARCHIVED'", "'SINGLE_ELIM'", "'DRAW'", "'HB-'", "result_source"] {
        assert!(!sql.contains(retired), "retired token {retired:?} must not exist in the schema");
    }
    // archived_at is a reserved nullable column only (C3 note 8).
    let columns = columns(&raw(&db), "tournaments");
    assert!(columns.contains(&"archived_at".to_string()));
    assert!(sql.contains("CHECK (archived_at IS NULL OR state = 'COMPLETED')") || !sql.contains("'ARCHIVED'"));
}

#[test]
fn schema_has_no_draw_or_scoring_columns() {
    let (_dir, _store, db) = file_store();
    let conn = raw(&db);
    for table in ["matches", "result_submissions", "participants", "tournaments"] {
        for column in columns(&conn, table) {
            let lower = column.to_lowercase();
            assert!(
                !lower.contains("draw") && !lower.contains("score") && !lower.contains("points")
                    && !lower.contains("goal") && !lower.contains("win_points"),
                "C1: no scoring column {table}.{column}"
            );
        }
    }
    // The outcome is WIN or LOSS only - there is no DRAW value to score.
    let sql = schema_sql(&conn);
    assert!(sql.contains("outcome IN ('WIN', 'LOSS')"));
    assert!(!sql.contains("'DRAW'"));
    assert!(!sql.contains("'TIE'"));
}

#[test]
fn presets_have_exactly_the_canonical_six_fields() {
    let (_dir, _store, db) = file_store();
    let conn = raw(&db);
    let data_columns: Vec<String> = columns(&conn, "presets")
        .into_iter()
        .filter(|c| !matches!(c.as_str(), "id" | "created_at" | "updated_at"))
        .collect();
    let mut expected = vec!["format", "name", "series_tag", "swiss_rounds", "tables_count", "top_cut_size"];
    expected.sort();
    assert_eq!(data_columns, expected, "C8: a preset is name, format, swiss_rounds, top_cut_size, tables_count, series_tag");
    for forbidden in ["retention", "scoring", "max_participants", "round_count", "draws", "late_join"] {
        assert!(!columns(&conn, "presets").iter().any(|c| c.contains(forbidden)), "C8: presets.{forbidden} must not exist");
    }
    // Swiss-only keys are NULL for single elimination (B13: swiss_rounds 1..16).
    let sql = schema_sql(&conn);
    assert!(sql.contains("swiss_rounds IS NULL OR swiss_rounds BETWEEN 1 AND 16"));
    assert!(sql.contains("CHECK (format <> 'SINGLE_ELIMINATION' OR (swiss_rounds IS NULL AND top_cut_size IS NULL))"));
}

#[test]
fn schema_constraints_accept_valid_and_reject_invalid_rows() {
    let (_dir, store, db) = file_store();
    let conn = raw(&db);
    // A valid row is accepted.
    conn.execute(
        "INSERT INTO tournaments (id, name, format, state, registration_open, round_count, current_round, seed, max_participants, revision, created_at, updated_at)
         VALUES (?1, 'Valid', 'SWISS_TOP_CUT', 'LOBBY', 1, 3, 0, 1, 64, 0, 1, 1)",
        [UUID_A],
    ).unwrap();
    // Each invalid shape is refused by a CHECK.
    let bad = |id: &str, state: &str, started: Option<i64>, completed: Option<i64>, purged: Option<i64>, fmt: &str| {
        conn.execute(
            "INSERT INTO tournaments (id, name, format, state, registration_open, round_count, current_round, seed, max_participants, revision, created_at, updated_at, started_at, completed_at, credential_purged_at)
             VALUES (?1, 'Bad', ?2, ?3, 1, 3, 0, 1, 64, 0, 1, 1, ?4, ?5, ?6)",
            rusqlite::params![id, fmt, state, started, completed, purged],
        )
    };
    let next_id = |n: u32| format!("01900000-0000-7000-8000-{:012x}", n);
    assert!(is_constraint_error(&bad(&next_id(1), "PLAYOFF", None, None, None, "SWISS_TOP_CUT").unwrap_err()));
    assert!(is_constraint_error(&bad(&next_id(2), "LOBBY", Some(1), None, None, "SWISS_TOP_CUT").unwrap_err()), "LOBBY has no started_at");
    assert!(is_constraint_error(&bad(&next_id(3), "COMPLETED", Some(1), None, None, "SWISS_TOP_CUT").unwrap_err()), "COMPLETED needs completed_at");
    assert!(is_constraint_error(&bad(&next_id(4), "COMPLETED", Some(1), Some(2), None, "SWISS_TOP_CUT").unwrap_err()), "COMPLETED needs credential_purged_at");
    assert!(is_constraint_error(&bad(&next_id(5), "IN_PROGRESS", Some(1), None, None, "ROUND_ROBIN").unwrap_err()));
    assert!(is_constraint_error(&bad(&next_id(6), "IN_PROGRESS", Some(1), None, None, "SWISS_TOP_CUT").unwrap_err()), "IN_PROGRESS needs registration_open = 0 and round_count >= 1");
    assert!(is_constraint_error(&conn.execute("INSERT INTO tournaments (id, name, format, state, round_count, current_round, seed, max_participants, revision, created_at, updated_at, started_at) VALUES (?1,'Bad','SWISS_TOP_CUT','IN_PROGRESS',0,0,1,64,0,1,1,1)", [&next_id(7)]).unwrap_err()), "round_count must be 1..16 once started");
    assert!(is_constraint_error(&conn.execute("INSERT INTO tournaments (id, name, format, state, round_count, current_round, seed, max_participants, revision, created_at, updated_at, started_at) VALUES (?1,'Bad','SWISS_TOP_CUT','IN_PROGRESS',17,0,1,64,0,1,1,1)", [&next_id(8)]).unwrap_err()));
    // Retired audit codes are refused; the canonical action list is closed.
    let insert_audit = |action: &str| {
        conn.execute(
            "INSERT INTO audit_events (occurred_at, actor_type, action, detail_json) VALUES (1, 'SYSTEM', ?1, '{}')",
            [action],
        )
    };
    insert_audit("RECOVERY_REDEEM_REFUSED").unwrap();
    insert_audit("TOURNAMENT_DELETED").unwrap();
    insert_audit("REGULAR_RETENTION_SWEEP").unwrap();
    assert!(is_constraint_error(&insert_audit("HB-R01").unwrap_err()));
    assert!(is_constraint_error(&insert_audit("MATCH_OVERRIDE").unwrap_err()), "MATCH_OVERRIDE requires a reason");
    // Preset bounds (C8 / B13).
    conn.execute(
        "INSERT INTO presets (id, name, format, swiss_rounds, top_cut_size, tables_count, created_at, updated_at) VALUES (?1, 'Sixteen', 'SWISS_TOP_CUT', 16, 8, 128, 1, 1)",
        [&next_id(9)],
    ).unwrap();
    assert!(is_constraint_error(&conn.execute("INSERT INTO presets (id, name, format, swiss_rounds, created_at, updated_at) VALUES (?1, 'Seventeen', 'SWISS_TOP_CUT', 17, 1, 1)", [&next_id(10)]).unwrap_err()));
    assert!(is_constraint_error(&conn.execute("INSERT INTO presets (id, name, format, swiss_rounds, created_at, updated_at) VALUES (?1, 'Mixed', 'SINGLE_ELIMINATION', 3, 1, 1)", [&next_id(11)]).unwrap_err()), "Swiss-only keys NULL for single elimination");
    // The store-level API agrees with the schema.
    let err = store.create_preset(hb_store::CreatePresetParams {
        name: "Too Many".into(),
        format: hb_core::domain::Format::SwissTopCut,
        swiss_rounds: Some(17),
        top_cut_size: None,
        tables_count: None,
        series_tag: None,
    }).unwrap_err();
    assert!(matches!(err, StoreError::DomainValidation(_)));
    drop(store);
}

#[test]
fn uq_participants_active_name_blocks_duplicates_but_allows_anonymized() {
    let (_dir, store, db) = file_store();
    let tid = create_swiss(&store, 2);
    let zelda = join(&store, &tid, "Zelda");
    join(&store, &tid, "Link");
    // Case-insensitive uniqueness among active participants (C4).
    for dup in ["ZELDA", "  zelda ", "ZeLdA"] {
        let err = store.join_tournament(&tid, dup).unwrap_err();
        assert!(matches!(err, StoreError::NameTaken), "{dup:?} must be NAME_TAKEN");
    }
    let conn = raw(&db);
    // Two anonymized rows MAY share one label: the partial index excludes them.
    conn.execute(
        "UPDATE participants SET display_name = 'Anonymous Player #9', name_key = 'anonymous player #9', anonymized_at = 5 WHERE id = ?1",
        [zelda.as_str()],
    ).unwrap();
    conn.execute(
        "UPDATE participants SET display_name = 'Anonymous Player #9', name_key = 'anonymous player #9', anonymized_at = 5
         WHERE tournament_id = ?1 AND display_name = 'Link'",
        [&tid],
    ).unwrap();
    // The freed name is joinable again, and only ONE active holder is tolerated.
    join(&store, &tid, "Zelda");
    assert!(matches!(store.join_tournament(&tid, "zelda").unwrap_err(), StoreError::NameTaken));
    // A dropped participant's name frees up too (C4).
    let second = store.get_snapshot(&tid, None).unwrap().participants.into_iter().find(|p| p.display_name == "Zelda").unwrap();
    store.drop_participant(&tid, &ParticipantId::new(second.id)).unwrap();
    join(&store, &tid, "zelda");
}

// ---------------------------------------------------------------------------
// Triggers
// ---------------------------------------------------------------------------

#[test]
fn match_seats_one_per_round_trigger_blocks_duplicates() {
    let (_dir, store, db) = file_store();
    let tid = create_swiss(&store, 2);
    let players: Vec<ParticipantId> = ["Alpha", "Beta", "Gamma", "Delta"].iter().map(|n| join(&store, &tid, n)).collect();
    start(&store, &tid);
    let snap = store.get_snapshot(&tid, None).unwrap();
    let opens = open_matches(&snap, 1);
    assert_eq!(opens.len(), 2);
    let (seats_a, seats_b) = (seats_of(&snap, &opens[0]), seats_of(&snap, &opens[1]));
    let conn = raw(&db);
    // INSERT a second seat for Alpha in the SAME round, in the other match.
    conn.execute("DELETE FROM match_seats WHERE match_id = ?1 AND slot = 1", [&opens[1]]).unwrap();
    let err = conn
        .execute(
            "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id) VALUES (?1, ?2, 1, ?3)",
            rusqlite::params![opens[1], tid, seats_a[0].as_str()],
        )
        .unwrap_err();
    assert!(is_constraint_error(&err), "one seat per round (insert)");
    // UPDATE the same way.
    conn.execute(
        "INSERT INTO match_seats (match_id, tournament_id, slot, participant_id) VALUES (?1, ?2, 1, ?3)",
        rusqlite::params![opens[1], tid, seats_b[1].as_str()],
    ).unwrap();
    let err = conn
        .execute(
            "UPDATE match_seats SET participant_id = ?3 WHERE match_id = ?1 AND slot = 1",
            rusqlite::params![opens[1], tid, players[0].as_str()],
        )
        .unwrap_err();
    assert!(is_constraint_error(&err), "one seat per round (update)");
    assert!(err.to_string().contains("already seated in round"));
}

#[test]
fn result_submissions_are_immutable() {
    let (_dir, store, db) = file_store();
    let tid = create_swiss(&store, 2);
    let players: Vec<ParticipantId> = ["Alpha", "Beta", "Gamma", "Delta"].iter().map(|n| join(&store, &tid, n)).collect();
    start(&store, &tid);
    let snap = store.get_snapshot(&tid, None).unwrap();
    let m0 = &open_matches(&snap, 1)[0];
    let seats = seats_of(&snap, m0);
    store.submit_match_result(&tid, m0, &seats[0], &seats[0], None).unwrap();
    let conn = raw(&db);
    // No UPDATE ever.
    let err = conn.execute("UPDATE result_submissions SET outcome = 'LOSS' WHERE match_id = ?1", [m0]).unwrap_err();
    assert!(is_constraint_error(&err) && err.to_string().contains("immutable"));
    // DELETE only via cancel-submit while PENDING_CONFIRM (the C3 carve-out).
    let deleted = conn.execute("DELETE FROM result_submissions WHERE match_id = ?1 AND participant_id = ?2", rusqlite::params![m0, seats[0].as_str()]).unwrap();
    assert_eq!(deleted, 1);
    // Once CONFIRMED the rows are immutable evidence for everyone.
    conn.execute("UPDATE matches SET status = 'OPEN' WHERE id = ?1", [m0]).unwrap();
    drop(conn);
    store.submit_match_result(&tid, m0, &seats[0], &seats[0], None).unwrap();
    store.submit_match_result(&tid, m0, &seats[1], &seats[0], None).unwrap();
    let conn = raw(&db);
    let err = conn.execute("DELETE FROM result_submissions WHERE match_id = ?1", [m0]).unwrap_err();
    assert!(is_constraint_error(&err) && err.to_string().contains("deletable only while the match is PENDING_CONFIRM"));
    let _ = players;
}

// ---------------------------------------------------------------------------
// Engine persistence
// ---------------------------------------------------------------------------

#[test]
fn start_single_elim_builds_full_tree_final_first() {
    let (_dir, store, _db) = file_store();
    let tid = create_single_elim(&store);
    for name in ["One", "Two", "Three", "Four", "Five", "Six"] {
        join(&store, &tid, name);
    }
    start(&store, &tid);
    let snap = store.get_snapshot(&tid, None).unwrap();
    // field_size 8 -> 3 rounds, created up front.
    let numbers: Vec<u32> = snap.rounds.iter().map(|r| r.number).collect();
    assert_eq!(numbers, vec![1, 2, 3]);
    assert_eq!(snap.rounds[0].matches.len(), 4, "quarterfinals");
    assert_eq!(snap.rounds[1].matches.len(), 2, "semis");
    assert_eq!(snap.rounds[2].matches.len(), 1, "final");
    assert_eq!(snap.rounds[0].status, RoundStatus::Active);
    assert_eq!(snap.rounds[1].status, RoundStatus::Scheduled);
    // The two BYEs (8 - 6) go to the top seeds and are pre-advanced into round 2.
    let byes: Vec<_> = snap.rounds[0].matches.iter().filter(|m| m.status == MatchStatus::Bye).collect();
    assert_eq!(byes.len(), 2);
    for bye in byes {
        let holder = snap.participants.iter().find(|p| p.id == bye.seats[0].participant_id).unwrap();
        assert!(holder.seed <= 2, "BYEs go to the top seeds");
        assert!(bye.winner_id.as_deref() == Some(holder.id.as_str()));
        assert_eq!(bye.resolved_by, Some(hb_core::domain::ResolvedBy::Bye));
        assert!(bye.table_number.is_none(), "BYE has no table");
        let next = snap.rounds[1].matches.iter().find(|m| Some(&m.id) == bye.next_match_id.as_ref()).unwrap();
        assert!(next.seats.iter().any(|s| s.participant_id == holder.id), "BYE winner pre-seeded");
    }
    // Every feeder links forward exactly once; the final links nowhere.
    for (idx, round) in snap.rounds.iter().enumerate() {
        for m in &round.matches {
            if idx + 1 < snap.rounds.len() {
                let next_id = m.next_match_id.clone().expect("feeder has a next match");
                assert!(snap.rounds[idx + 1].matches.iter().any(|n| n.id == next_id));
                assert!(m.next_slot.is_some());
            } else {
                assert!(m.next_match_id.is_none() && m.next_slot.is_none(), "final has no next match");
            }
        }
    }
    assert_eq!(snap.tournament.round_count, 3);
    assert_eq!(snap.tournament.state, TournamentStatus::InProgress);
}

#[test]
fn schema_foreign_key_check_after_flows() {
    let (_dir, store, db) = file_store();
    // A full flow across every FK-carrying table.
    let tid = create_swiss(&store, 2);
    let players: Vec<ParticipantId> = ["Alpha", "Beta", "Gamma", "Delta"].iter().map(|n| join(&store, &tid, n)).collect();
    let preset = store.create_preset(hb_store::CreatePresetParams {
        name: "P".into(), format: hb_core::domain::Format::SwissTopCut, swiss_rounds: Some(2), top_cut_size: None, tables_count: Some(4), series_tag: None,
    }).unwrap();
    store.clone_tournament(&tid).unwrap();
    store.record_attendance("Alpha", &tid, Some(players[0].as_str())).unwrap();
    store.late_join_participant(&tid, "Late").unwrap();
    start(&store, &tid);
    let snap = store.get_snapshot(&tid, None).unwrap();
    for mid in open_matches(&snap, 1) {
        let seats = seats_of(&snap, &mid);
        store.submit_match_result(&tid, &mid, &seats[0], &seats[0], None).unwrap();
        store.submit_match_result(&tid, &mid, &seats[1], &seats[0], None).unwrap();
    }
    store.mint_recovery_token(&tid, &players[1]).unwrap();
    store.conclude_tournament(&tid).unwrap();
    store.delete_preset(&preset.id).unwrap();
    store.delete_tournament(&tid, "Schema Night").unwrap();
    let conn = raw(&db);
    let mut stmt = conn.prepare("PRAGMA foreign_key_check").unwrap();
    let violations = stmt.query_map([], |_| Ok(())).unwrap().count();
    assert_eq!(violations, 0, "no dangling foreign key after the flows");
}

#[test]
fn wal_pragmas_are_applied_and_durable() {
    let (_dir, store, db) = file_store();
    // Applied on this connection.
    assert_eq!(store.pragma("journal_mode").unwrap(), "wal");
    assert_eq!(store.pragma("foreign_keys").unwrap(), "1");
    assert_eq!(store.pragma("busy_timeout").unwrap(), "5000");
    assert_eq!(store.pragma("synchronous").unwrap(), "1");
    assert_eq!(store.pragma("secure_delete").unwrap(), "1");
    // Applied on EVERY connection: a second raw connection sees the WAL header.
    let conn = raw(&db);
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal", "journal_mode is persistent in the file header");
    // A write lands in the WAL and survives a checkpoint + reopen intact.
    let tid = create_swiss(&store, 2);
    join(&store, &tid, "Durable");
    assert!(db.with_extension("db-wal").exists(), "-wal beside the database");
    store.wal_checkpoint_truncate().unwrap();
    drop(conn);
    drop(store);
    let store = Store::open(&db).unwrap();
    let conn = raw(&db);
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(integrity, "ok");
    let snapshot = store.get_snapshot(&tid, None).unwrap();
    assert_eq!(snapshot.participants.len(), 1);
    assert_eq!(snapshot.participants[0].display_name, "Durable");
}
