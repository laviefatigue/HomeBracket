//! hb-store security suite (spec-homebracket.md Unified Test Registry, row
//! "hb-store/tests/security.rs"). Raw SQL (dev-dependency rusqlite) is used only
//! to inspect rows and to inject faults that would be impossible to provoke
//! through the public API.

use std::sync::Arc;

use hb_core::domain::{Format, MatchStatus, ParticipantId, ResolvedBy, TournamentStatus};
use hb_core::dto::TournamentSnapshot;
use hb_store::{CreateTournamentParams, Store, StoreError};

fn mem() -> Store {
    Store::open_in_memory().expect("in-memory store")
}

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
    // One unredeemed pass is outstanding when the final is reported.
    store.mint_recovery_token(&tid, &players[1].id).expect("mint");
    let snap = snapshot(store, &tid);
    let final_match = snap.rounds[0].matches[0].id.clone();
    agree(store, &tid, &final_match, &snap);
    (tid, players)
}

// ---------------------------------------------------------------------------
// T3 - one immutable transition per match, replay and concurrent double submit
// ---------------------------------------------------------------------------

#[test]
fn t3_replay_and_concurrent_double_submit_single_transition() {
    let store = mem();
    let (tid, _players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    store.submit_match_result(&tid, &m0, &s[0], &s[0], None).expect("first vote");

    // Replay by the same voter is refused and writes nothing (UNIQUE + explicit guard).
    let before = revision(&store, &tid);
    match store.submit_match_result(&tid, &m0, &s[0], &s[0], None) {
        Err(StoreError::DuplicateSubmission) => {}
        other => panic!("replay must be DUPLICATE_SUBMISSION, got {other:?}"),
    }
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).submission_count, 1);
    assert_eq!(revision(&store, &tid), before, "a refused replay bumps no revision");

    // Ten threads race the second (agreeing) vote: EXACTLY ONE transition happens.
    let store = Arc::new(store);
    let barrier = Arc::new(std::sync::Barrier::new(10));
    let mut handles = Vec::new();
    for _ in 0..10 {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let (tid, m0, voter, winner) = (tid.clone(), m0.clone(), s[1].clone(), s[0].clone());
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            store.submit_match_result(&tid, &m0, &voter, &winner, None)
        }));
    }
    let mut confirmed = 0;
    let mut refused = 0;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(MatchStatus::Confirmed) => confirmed += 1,
            Ok(other) => panic!("a losing racer must not succeed, got {other:?}"),
            Err(StoreError::MatchNotReportable) | Err(StoreError::DuplicateSubmission) => refused += 1,
            Err(other) => panic!("unexpected refusal: {other:?}"),
        }
    }
    assert_eq!(confirmed, 1, "exactly one dual confirmation");
    assert_eq!(refused, 9);
    let after = snapshot(&store, &tid);
    let view = match_of(&after, &m0);
    assert_eq!(view.status, MatchStatus::Confirmed);
    assert_eq!(view.resolved_by, Some(ResolvedBy::DualConfirm));
    assert_eq!(view.submission_count, 2, "exactly two immutable submissions");
    assert_eq!(view.winner_id.as_deref(), Some(s[0].as_str()));
}

// ---------------------------------------------------------------------------
// T5 - expiry, single use, old sessions revoked
// ---------------------------------------------------------------------------

#[test]
fn t5_recovery_expired_and_revokes_old_sessions() {
    let (_dir, store, db) = file();
    let now = Arc::new(std::sync::atomic::AtomicI64::new(1_700_000_000_000));
    store.set_clock(Box::new({
        let now = Arc::clone(&now);
        move || now.load(std::sync::atomic::Ordering::SeqCst)
    }));
    let (tid, players) = started_four(&store);
    // The first session is live before redemption.
    store.resolve_participant_session(&tid, &players[1].token).expect("old session live");

    // An expired code is refused and audited with the exact internal reason.
    let expired_code = store.mint_recovery_token(&tid, &players[1].id).expect("mint");
    now.fetch_add(300_000 + 1, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(store.redeem_recovery_token(&expired_code), Err(StoreError::RecoveryUnavailable)));
    let refused = audit(&store, &tid).into_iter().find(|e| e.action == "RECOVERY_REDEEM_REFUSED").expect("refusal audited");
    assert_eq!(refused.detail["reason"], "EXPIRED");

    // A fresh code redeems once and revokes every prior session.
    let code = store.mint_recovery_token(&tid, &players[1].id).expect("mint 2");
    let (redeemed_tid, pid, token) = store.redeem_recovery_token(&code).expect("redeem");
    assert_eq!(redeemed_tid, tid);
    assert_eq!(pid, players[1].id);
    assert!(matches!(store.resolve_participant_session(&tid, &players[1].token), Err(StoreError::SessionInvalid)), "old session revoked");
    store.resolve_participant_session(&tid, &token).expect("fresh session live");

    // Single use: the redeemed code is gone (UNKNOWN on replay). A replayed code
    // has no token row left, so its refusal is a GLOBAL audit row (C9).
    assert!(matches!(store.redeem_recovery_token(&code), Err(StoreError::RecoveryUnavailable)));
    let expired_reasons: Vec<String> = audit(&store, &tid).into_iter().filter(|e| e.action == "RECOVERY_REDEEM_REFUSED").map(|e| e.detail["reason"].as_str().unwrap().to_string()).collect();
    assert_eq!(expired_reasons, vec!["EXPIRED".to_string()], "the expired code's refusal is attributed to its token row");
    let global: Vec<String> = raw(&db)
        .prepare("SELECT detail_json FROM audit_events WHERE action = 'RECOVERY_REDEEM_REFUSED' AND tournament_id IS NULL")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let global: Vec<String> = global.iter().map(|d| serde_json::from_str::<serde_json::Value>(d).unwrap()["reason"].as_str().unwrap().to_string()).collect();
    assert_eq!(global, vec!["UNKNOWN".to_string()], "a replayed, purged code is recorded as UNKNOWN");
}

// ---------------------------------------------------------------------------
// T10 - parameterized SQL + concurrent writers
// ---------------------------------------------------------------------------

#[test]
fn t10_sql_injection_parameterized() {
    let store = mem();
    // An apostrophe in an event name is data, not SQL.
    let tid = swiss(&store, "O'Brien's Cup", 2);
    // A classic payload is a (short) legal display name and is stored verbatim.
    let payload = "a'; DROP TABLE t;--";
    let p = join(&store, &tid, payload);
    let snap = snapshot(&store, &tid);
    assert_eq!(snap.participants.iter().find(|x| x.id == p.id.as_str()).unwrap().display_name, payload);
    // Identifier-shaped inputs never widen a lookup.
    assert!(matches!(store.get_tournament("x' OR '1'='1"), Err(StoreError::NotFound { .. })));
    assert!(matches!(store.join_tournament("' OR 1=1 --", "Nobody"), Err(StoreError::NotFound { .. })));
    assert!(matches!(store.get_tournament(&format!("{tid}' OR '1'='1")), Err(StoreError::NotFound { .. })));
    // The tables are intact and the audit trail is intact.
    join(&store, &tid, "Beta");
    join(&store, &tid, "Gamma");
    join(&store, &tid, "Delta");
    start(&store, &tid);
    let reason = "it's over 9000!";
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    store.override_match_result(&tid, &m0, &s[0], reason, None).expect("override with quoted reason");
    let row = audit(&store, &tid).into_iter().find(|e| e.action == "MATCH_OVERRIDE").unwrap();
    assert_eq!(row.reason.as_deref(), Some(reason));
    assert_eq!(snapshot(&store, &tid).participants.len(), 4);
}

#[test]
fn t10_concurrent_writes_serialize_without_busy_500() {
    let (_dir, store, _db) = file();
    let tid = store
        .create_tournament(CreateTournamentParams { name: "Flood".into(), round_count: Some(3), max_participants: Some(256), ..Default::default() })
        .unwrap()
        .id;
    let store = Arc::new(store);
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for thread in 0..8 {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let tid = tid.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            (0..10)
                .map(|i| store.join_tournament(&tid, &format!("Player {thread}-{i}")))
                .collect::<Result<Vec<_>, _>>()
        }));
    }
    let mut joined = 0;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(outcomes) => joined += outcomes.len(),
            Err(StoreError::Sql(err)) => panic!("a serialized writer must never surface SQLITE_BUSY ({err})"),
            Err(other) => panic!("unexpected refusal: {other:?}"),
        }
    }
    assert_eq!(joined, 80);
    assert_eq!(snapshot(&store, &tid).participants.len(), 80);
    let seeds: std::collections::BTreeSet<u32> = snapshot(&store, &tid).participants.iter().map(|p| p.seed).collect();
    assert_eq!(seeds.len(), 80, "seeds stay unique under concurrency");
}

// ---------------------------------------------------------------------------
// T13 - completion purges every credential in the concluding transaction
// ---------------------------------------------------------------------------

#[test]
fn t13_completion_purges_credentials_atomically() {
    let (_dir, store, _db) = file();
    let (tid, players) = conclude_two_player_knockout(&store);
    // Before: two sessions + one unredeemed recovery token existed.
    let summary = store.get_tournament(&tid).unwrap();
    assert_eq!(summary.state, TournamentStatus::Completed);
    assert_eq!(summary.completed_at, summary.credential_purged_at, "completion and purge share one timestamp (one transaction)");
    let counts = store.credential_counts(&tid).unwrap();
    assert_eq!((counts.participant_sessions, counts.recovery_tokens), (0, 0));
    for player in &players {
        assert!(matches!(store.resolve_participant_session(&tid, &player.token), Err(StoreError::SessionInvalid)), "no session survives");
    }
    let auto = audit(&store, &tid).into_iter().find(|e| e.action == "TOURNAMENT_AUTO_COMPLETED").expect("auto completion audited");
    assert_eq!(auto.detail["sessions_deleted"], 2);
    assert!(auto.detail["recovery_tokens_deleted"].as_u64().unwrap() >= 1);
    // An organizer conclusion purges too, and a concluded event is idempotent.
    let (tid2, players2) = started_four(&store);
    store.mint_recovery_token(&tid2, &players2[0].id).unwrap();
    store.conclude_tournament(&tid2).expect("conclude");
    assert_eq!(store.credential_counts(&tid2).unwrap().participant_sessions, 0);
    assert_eq!(store.credential_counts(&tid2).unwrap().recovery_tokens, 0);
    store.conclude_tournament(&tid2).expect("idempotent re-conclude");
}
