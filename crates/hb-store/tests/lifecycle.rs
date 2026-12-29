//! hb-store security suite (spec-homebracket.md Unified Test Registry, row
//! "hb-store/tests/security.rs"). Raw SQL (dev-dependency rusqlite) is used only
//! to inspect rows and to inject faults that would be impossible to provoke
//! through the public API.


use hb_core::domain::{Format, MatchId, MatchStatus, ParticipantId, ResolvedBy, TournamentStatus};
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

fn audit_actions(store: &Store, tid: &str) -> Vec<String> {
    audit(store, tid).into_iter().map(|e| e.action).collect()
}

fn revision(store: &Store, tid: &str) -> u64 {
    store.get_tournament(tid).unwrap().revision
}

fn agree(store: &Store, tid: &str, mid: &str, snap: &TournamentSnapshot) {
    let s = seats(snap, mid);
    store.submit_match_result(tid, mid, &s[0], &s[0], None).expect("vote");
    store.submit_match_result(tid, mid, &s[1], &s[0], None).expect("agree");
}




// ---------------------------------------------------------------------------
// Report atomicity + dual confirm
// ---------------------------------------------------------------------------

#[test]
fn report_transaction_is_all_or_nothing() {
    let (_dir, store, db) = file();
    let (tid, _players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    let before = revision(&store, &tid);

    // Force a failure AFTER the submission insert: the match UPDATE aborts.
    let conn = raw(&db);
    conn.execute_batch("CREATE TRIGGER boom BEFORE UPDATE OF status ON matches BEGIN SELECT RAISE(ABORT, 'boom'); END;").unwrap();
    assert!(store.submit_match_result(&tid, &m0, &s[0], &s[0], None).is_err(), "the injected fault fails the report");
    let rows: i64 = conn.query_row("SELECT COUNT(*) FROM result_submissions WHERE match_id = ?1", [&m0], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0, "the submission rolled back with the failed update");
    assert_eq!(revision(&store, &tid), before, "no revision bump for a failed report");
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).status, MatchStatus::Open);
    conn.execute_batch("DROP TRIGGER boom").unwrap();
    drop(conn);

    // Fully applies: submission + status + revision in one transaction.
    store.submit_match_result(&tid, &m0, &s[0], &s[0], None).expect("vote");
    let after_vote = snapshot(&store, &tid);
    let view = match_of(&after_vote, &m0);
    assert_eq!(view.status, MatchStatus::PendingConfirm);
    assert_eq!(view.submission_count, 1);
    assert_eq!(revision(&store, &tid), before + 1);
    // And a refused report (winner not seated) changes nothing.
    let before = revision(&store, &tid);
    let outsider = ParticipantId::new("01900000-0000-7000-8000-0000000000ff".to_string());
    assert!(matches!(store.submit_match_result(&tid, &m0, &s[1], &outsider, None), Err(StoreError::WinnerNotSeated)));
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).submission_count, 1);
    assert_eq!(revision(&store, &tid), before);
}

#[test]
fn dual_confirm_advances_exactly_once() {
    let store = mem();
    let (tid, _players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let opens = open_matches(&snap, 1);
    let before = revision(&store, &tid);
    agree(&store, &tid, &opens[0], &snap);
    agree(&store, &tid, &opens[1], &snap);
    // Both matches CONFIRMED by DUAL_CONFIRM; round 1 COMPLETED, round 2 ACTIVE - once.
    let after = snapshot(&store, &tid);
    for mid in &opens {
        let view = match_of(&after, mid);
        assert_eq!(view.status, MatchStatus::Confirmed);
        assert_eq!(view.resolved_by, Some(ResolvedBy::DualConfirm));
    }
    assert_eq!(after.rounds.len(), 2, "exactly one next round was generated");
    assert_eq!(round(&after, 1).status, hb_core::domain::RoundStatus::Completed);
    assert_eq!(round(&after, 2).status, hb_core::domain::RoundStatus::Active);
    assert_eq!(open_matches(&after, 2).len(), 2);
    // Four public mutations (four votes) = four revisions; a dual-confirm
    // agreement writes NO audit row (C3 note 6) - it is evidenced by the match.
    assert_eq!(after.tournament.revision, before + 4);
    let actions = audit_actions(&store, &tid);
    assert!(!actions.iter().any(|a| a.contains("DUAL") || a.contains("CONFIRM")), "no audit row for an agreement: {actions:?}");
    // Exactly once: nothing left to advance, and a third report is refused.
    assert_eq!(store.advance_if_ready(&tid).unwrap(), false);
    assert!(matches!(store.advance_round(&tid), Err(StoreError::RoundNotComplete)));
    assert!(matches!(store.submit_match_result(&tid, &opens[0], &seats(&after, &opens[0])[0], &seats(&after, &opens[0])[0], None), Err(StoreError::MatchNotReportable)));
    assert_eq!(snapshot(&store, &tid).rounds.len(), 2);
}

// ---------------------------------------------------------------------------
// C3 cancel-submit contract
// ---------------------------------------------------------------------------

#[test]
fn cancel_submit_deletes_own_vote_and_reopens_match() {
    let store = mem();
    let (tid, _players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    store.submit_match_result(&tid, &m0, &s[0], &s[0], None).expect("vote");
    let before = revision(&store, &tid);
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).status, MatchStatus::PendingConfirm);

    // The owner cancels: exactly their row is deleted, the match returns to OPEN.
    let outcome = store.cancel_match_submission(&tid, &m0, &s[0]).expect("cancel");
    assert!(outcome.deleted, "B5: the caller's own vote was deleted");
    assert_eq!(outcome.status, MatchStatus::Open);
    let snap_now = snapshot(&store, &tid);
    let view = match_of(&snap_now, &m0);
    assert_eq!(view.status, MatchStatus::Open);
    assert_eq!(view.submission_count, 0);
    assert_eq!(revision(&store, &tid), before + 1, "one revision for the public change");
    // No audit row (participant action) and the vote can be cast again.
    assert!(!audit_actions(&store, &tid).iter().any(|a| a.contains("SUBMIT")));
    assert_eq!(store.submit_match_result(&tid, &m0, &s[0], &s[0], None).unwrap(), MatchStatus::PendingConfirm);
}

#[test]
fn cancel_submit_refused_once_disputed_or_confirmed() {
    let store = mem();
    let (tid, _players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let (m0, m1) = (open_matches(&snap, 1)[0].clone(), open_matches(&snap, 1)[1].clone());
    let s0 = seats(&snap, &m0);
    // DISPUTED: submissions are immutable evidence; cancel is refused.
    store.submit_match_result(&tid, &m0, &s0[0], &s0[0], None).unwrap();
    store.submit_match_result(&tid, &m0, &s0[1], &s0[1], None).unwrap();
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).status, MatchStatus::Disputed);
    let before = revision(&store, &tid);
    assert!(matches!(store.cancel_match_submission(&tid, &m0, &s0[0]), Err(StoreError::MatchNotReportable)));
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).submission_count, 2, "evidence intact");
    assert_eq!(revision(&store, &tid), before);
    // CONFIRMED (organizer resolve): terminal for everyone, organizer included.
    store.override_match_result(&tid, &m0, &s0[0], "table 3 double hit", None).unwrap();
    assert!(matches!(store.cancel_match_submission(&tid, &m0, &s0[0]), Err(StoreError::MatchNotReportable)));
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).submission_count, 2);
    // OPEN has nothing to cancel.
    assert!(matches!(store.cancel_match_submission(&tid, &m1, &seats(&snap, &m1)[0]), Err(StoreError::MatchNotReportable)));
    // PENDING_CONFIRM + no vote of the caller's: idempotent no-op, nothing written.
    let s1 = seats(&snap, &m1);
    store.submit_match_result(&tid, &m1, &s1[0], &s1[0], None).unwrap();
    let before = revision(&store, &tid);
    let outcome = store.cancel_match_submission(&tid, &m1, &s1[1]).expect("idempotent");
    assert!(!outcome.deleted, "B5: nothing was deleted");
    assert_eq!(match_of(&snapshot(&store, &tid), &m1).status, MatchStatus::PendingConfirm, "the pending vote stays");
    assert_eq!(revision(&store, &tid), before, "a no-op bumps no revision");
    // B5 guard order: a caller seated in the OTHER match is NOT_SEATED before any
    // status answer, and nothing is written.
    let err = store.cancel_match_submission(&tid, &m1, &s0[0]).unwrap_err();
    assert!(matches!(err, StoreError::NotSeated), "unseated caller -> NOT_SEATED, got {err:?}");
    assert_eq!(match_of(&snapshot(&store, &tid), &m1).submission_count, 1);
    assert_eq!(revision(&store, &tid), before);
}

// ---------------------------------------------------------------------------
// Live organizer ops: atomic, audited, state-aware
// ---------------------------------------------------------------------------

#[test]
fn live_ops_are_atomic_audited_and_respect_match_state() {
    let store = mem();
    let (tid, players) = started_four(&store);
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s0 = seats(&snap, &m0);

    // Swap seats inside an OPEN match: audited, revision +1.
    let before = revision(&store, &tid);
    store.swap_seats(&tid, (&MatchId::new(m0.clone()), 0), (&MatchId::new(m0.clone()), 1)).expect("swap");
    assert_eq!(seats(&snapshot(&store, &tid), &m0)[0], s0[1]);
    assert_eq!(revision(&store, &tid), before + 1);
    assert!(audit_actions(&store, &tid).contains(&"SEATS_SWAPPED".to_string()));

    // With a pending vote the match is no longer swappable: refused, nothing written.
    store.submit_match_result(&tid, &m0, &s0[1], &s0[1], None).unwrap();
    let before = revision(&store, &tid);
    let audits = audit(&store, &tid).len();
    assert!(matches!(store.swap_seats(&tid, (&MatchId::new(m0.clone()), 0), (&MatchId::new(m0.clone()), 1)), Err(StoreError::MatchNotSwappable)));
    assert_eq!(revision(&store, &tid), before);
    assert_eq!(audit(&store, &tid).len(), audits, "a refused op writes no audit row");

    // No BYE in this even round -> ROUND_HAS_NO_BYE, nothing written.
    assert!(matches!(store.assign_bye(&tid, &players[1].id), Err(StoreError::RoundHasNoBye)));
    assert_eq!(revision(&store, &tid), before);

    // BYE swap in an odd round moves the BYE to the target and audits it.
    let tid3 = swiss(&store, "Odd Three", 2);
    let three = vec![join(&store, &tid3, "A"), join(&store, &tid3, "B"), join(&store, &tid3, "C")];
    start(&store, &tid3);
    let odd = snapshot(&store, &tid3);
    let bye = odd.rounds[0].matches.iter().find(|m| m.status == MatchStatus::Bye).unwrap();
    assert_eq!(bye.seats[0].participant_id, three[2].id.as_str(), "BYE goes to the lowest-ranked seed");
    let before = revision(&store, &tid3);
    store.assign_bye(&tid3, &three[1].id).expect("bye swap");
    let odd = snapshot(&store, &tid3);
    let bye = odd.rounds[0].matches.iter().find(|m| m.status == MatchStatus::Bye).unwrap();
    assert_eq!(bye.seats[0].participant_id, three[1].id.as_str());
    assert_eq!(revision(&store, &tid3), before + 1);
    assert!(audit_actions(&store, &tid3).contains(&"BYE_SWAPPED".to_string()));

    // Rename: audited; a taken name is refused with nothing written.
    store.rename_participant(&tid, &players[2].id, "Gamma Ray").expect("rename");
    assert!(audit_actions(&store, &tid).contains(&"PARTICIPANT_RENAMED".to_string()));
    assert!(matches!(store.rename_participant(&tid, &players[3].id, "alpha"), Err(StoreError::NameTaken)));

    // Drop a seated player: forfeit to the opponent, audited twice (drop + forfeit).
    let drop_tid = swiss(&store, "Drop Night", 2);
    let _dp = vec![join(&store, &drop_tid, "A"), join(&store, &drop_tid, "B"), join(&store, &drop_tid, "C"), join(&store, &drop_tid, "D")];
    start(&store, &drop_tid);
    let ds = snapshot(&store, &drop_tid);
    let dm = open_matches(&ds, 1)[0].clone();
    let dseats = seats(&ds, &dm);
    let dropped = store.drop_participant(&drop_tid, &dseats[1]).expect("drop");
    assert_eq!(dropped.status, hb_core::domain::ParticipantStatus::Dropped);
    let snap_now = snapshot(&store, &drop_tid);
    let view = match_of(&snap_now, &dm);
    assert_eq!(view.status, MatchStatus::Confirmed);
    assert_eq!(view.winner_id.as_deref(), Some(dseats[0].as_str()));
    assert_eq!(view.resolved_by, Some(ResolvedBy::AdminOverride));
    let actions = audit_actions(&store, &drop_tid);
    assert!(actions.contains(&"PARTICIPANT_DROPPED".to_string()) && actions.contains(&"FORFEIT_AWARDED".to_string()));
    assert_eq!(store.credential_counts(&drop_tid).unwrap().participant_sessions, 3, "the dropped player's session is purged");
    // Re-enter during a Swiss round: ACTIVE again from the NEXT round, audited.
    let re = store.reenter_participant(&drop_tid, &dseats[1]).expect("reenter");
    assert_eq!(re.status, hb_core::domain::ParticipantStatus::Active);
    assert_eq!(re.entry_round, 2);
    assert!(audit_actions(&store, &drop_tid).contains(&"PARTICIPANT_REENTERED".to_string()));
    // Refusals write nothing.
    let before = revision(&store, &drop_tid);
    assert!(matches!(store.reenter_participant(&drop_tid, &dseats[0]), Err(StoreError::InvalidState(_))));
    assert_eq!(revision(&store, &drop_tid), before);
}

// ---------------------------------------------------------------------------
// C7 - late join / re-enter pair from the next round, never a mid-round BYE
// ---------------------------------------------------------------------------

#[test]
fn late_join_and_reenter_pair_from_next_round_without_bye() {
    let store = mem();
    let (tid, _players) = started_four(&store);
    let before = snapshot(&store, &tid);
    assert_eq!(open_matches(&before, 1).len(), 2);
    assert!(!before.rounds[0].matches.iter().any(|m| m.status == MatchStatus::Bye));

    // Late join mid-round: ACTIVE from round 2, a pass QR is minted, round 1 is
    // untouched - NO match and NO BYE is created for the current round.
    let (late, code) = store.late_join_participant(&tid, "Newbie").expect("late join");
    assert_eq!(late.status, hb_core::domain::ParticipantStatus::Active);
    assert_eq!(late.entry_round, 2);
    assert!(!code.is_empty());
    let after = snapshot(&store, &tid);
    assert_eq!(serde_json::to_value(&after.rounds).unwrap(), serde_json::to_value(&before.rounds).unwrap(), "round 1 unchanged by the late join");
    assert!(!after.rounds[0].matches.iter().any(|m| m.seats.iter().any(|s| s.participant_id == late.id.as_str())), "no mid-round seat");
    assert!(audit_actions(&store, &tid).contains(&"PARTICIPANT_ADDED".to_string()));
    // Late join is refused once elimination rounds are played.
    let ko = single_elim(&store, "Knockout");
    for n in ["R1", "R2", "R3", "R4"] {
        join(&store, &ko, n);
    }
    start(&store, &ko);
    assert!(matches!(store.late_join_participant(&ko, "Late"), Err(StoreError::InvalidState(_))));

    // Drop + re-enter: entry_round = current + 1, no seat in the current round.
    let ds = snapshot(&store, &tid);
    let dm = open_matches(&ds, 1)[0].clone();
    let dseats = seats(&ds, &dm);
    let dropped_id = &dseats[1];
    store.drop_participant(&tid, dropped_id).expect("drop");
    let re = store.reenter_participant(&tid, dropped_id).expect("reenter");
    assert_eq!(re.entry_round, 2);

    // Complete round 1: both the late join and the re-entrant pair from round 2.
    for mid in open_matches(&snapshot(&store, &tid), 1) {
        let s = snapshot(&store, &tid);
        let seats = seats(&s, &mid);
        store.submit_match_result(&tid, &mid, &seats[0], &seats[0], None).unwrap();
        store.submit_match_result(&tid, &mid, &seats[1], &seats[0], None).unwrap();
    }
    let r2 = snapshot(&store, &tid);
    let seated: Vec<&str> = round(&r2, 2).matches.iter().flat_map(|m| m.seats.iter()).map(|s| s.participant_id.as_str()).collect();
    assert_eq!(seated.iter().filter(|p| **p == late.id.as_str()).count(), 1, "Newbie is paired exactly once in round 2");
    assert_eq!(seated.iter().filter(|p| **p == dropped_id.as_str()).count(), 1, "the re-entrant is paired exactly once in round 2");
    // Five eligible entrants -> exactly one BYE in round 2 (the odd-count BYE), not a late-join BYE.
    assert_eq!(round(&r2, 2).matches.iter().filter(|m| m.status == MatchStatus::Bye).count(), 1);
}

// ---------------------------------------------------------------------------
// AC-N7 - Run Again
// ---------------------------------------------------------------------------

#[test]
fn run_again_clone_fresh_credentials() {
    let store = mem();
    let preset = store
        .create_preset(hb_store::CreatePresetParams {
            name: "Weekly Swiss".into(),
            format: Format::SwissTopCut,
            swiss_rounds: Some(3),
            top_cut_size: Some(4),
            tables_count: Some(6),
            series_tag: Some("Dice Throne".into()),
        })
        .unwrap();
    let source = store
        .create_tournament(CreateTournamentParams { name: "Friday".into(), max_participants: Some(32), preset_id: Some(preset.id.clone()), ..Default::default() })
        .unwrap();
    assert_eq!(source.tables_count, Some(6), "tables_count is copied from the preset (C8 / B13)");
    for n in ["Alpha", "Beta", "Gamma", "Delta"] {
        join(&store, &source.id, n);
    }
    start(&store, &source.id);
    assert_eq!(store.credential_counts(&source.id).unwrap().participant_sessions, 4);

    let clone = store.clone_tournament(&source.id).expect("clone");
    assert_ne!(clone.id, source.id);
    assert_eq!(clone.state, TournamentStatus::Lobby);
    assert_eq!(clone.revision, 0);
    assert!(clone.started_at.is_none());
    assert_eq!(clone.name, source.name, "settings carry over to the Run Again clone");
    assert_eq!(clone.series_tag, source.series_tag);
    assert_eq!(clone.round_count, source.round_count);
    assert_eq!(clone.top_cut_size, source.top_cut_size);
    assert_eq!(clone.tables_count, source.tables_count);
    assert_eq!(clone.preset_id, source.preset_id);
    assert_eq!(clone.format, source.format);
    assert_eq!(snapshot(&store, &clone.id).tournament.max_participants, snapshot(&store, &source.id).tournament.max_participants);
    // Empty roster, zero credentials.
    assert_eq!(clone.participant_count, 0);
    assert!(snapshot(&store, &clone.id).participants.is_empty());
    assert!(snapshot(&store, &clone.id).rounds.is_empty());
    assert_eq!(store.credential_counts(&clone.id).unwrap().participant_sessions, 0);
    assert_eq!(store.credential_counts(&clone.id).unwrap().recovery_tokens, 0);
    let run_again = audit(&store, &clone.id).into_iter().find(|e| e.action == "RUN_AGAIN").expect("RUN_AGAIN audited");
    assert_eq!(run_again.detail["source_tournament_id"], source.id.as_str());
    // The source is untouched.
    assert_eq!(store.get_tournament(&source.id).unwrap().state, TournamentStatus::InProgress);
    assert_eq!(store.credential_counts(&source.id).unwrap().participant_sessions, 4);
}

// ---------------------------------------------------------------------------
// AC-N8 / C13 - regulars tally, merge, counter pass, forget
// ---------------------------------------------------------------------------

#[test]
fn regulars_tally_merge_forget() {
    let (_dir, store, db) = file();
    let tid = swiss(&store, "Regulars Night", 2);
    let ada = join(&store, &tid, "Ada");
    let bo = join(&store, &tid, "Bo");
    // Organizer tally links each roster participant (B6).
    let ada_alias = store.record_attendance("Ada", &tid, Some(ada.id.as_str())).unwrap();
    let bo_alias = store.record_attendance("Bo", &tid, Some(bo.id.as_str())).unwrap();
    assert_ne!(ada_alias.id, bo_alias.id);
    // Per-event dedupe.
    store.record_attendance("Ada", &tid, Some(ada.id.as_str())).unwrap();
    assert_eq!(store.list_regulars().unwrap().iter().find(|a| a.id == ada_alias.id).unwrap().attendance_count, 1);

    // Counter check-in mints a single-event 5-minute single-use pass (C13).
    let checkin = store.counter_checkin_by_name(&tid, "Dee", true).expect("counter check-in");
    assert_eq!(checkin.participant.display_name, "Dee");
    assert!(!checkin.pass_code.is_empty());
    let conn = raw(&db);
    let (created, expires): (i64, i64) = conn
        .query_row("SELECT created_at, expires_at FROM recovery_tokens WHERE participant_id = ?1", [checkin.participant.id.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(expires - created, 300_000, "300-second TTL");
    let issued = audit(&store, &tid).into_iter().find(|e| e.action == "RECOVERY_ISSUED").unwrap();
    assert_eq!(issued.detail["recovery_ttl_ms"], 300_000);
    // Single use: redeemed once, gone afterwards.
    let (redeemed_tid, pid, token) = store.redeem_recovery_token(&checkin.pass_code).expect("redeem the pass");
    assert_eq!((redeemed_tid.as_str(), pid.as_str()), (tid.as_str(), checkin.participant.id.as_str()));
    store.resolve_participant_session(&tid, &token).expect("fresh session");
    assert!(matches!(store.redeem_recovery_token(&checkin.pass_code), Err(StoreError::RecoveryUnavailable)));

    // Merge Bo into Ada: the same-event attendance dedupes away (one tally), and
    // Bo's historical roster row is NOT renamed by a merge.
    let merged = store.merge_regulars(&bo_alias.id, &ada_alias.id).expect("merge");
    assert_eq!(merged.attendance_count, 1);
    assert_eq!(snapshot(&store, &tid).participants.iter().find(|p| p.id == bo.id.as_str()).unwrap().display_name, "Bo");

    // Forget: the alias AND its linked roster rows take one Anonymous label; the
    // affected tournament is reported for the SSE revision (B6).
    let outcome = store.forget_regular_with_count(&ada_alias.id).expect("forget");
    assert!(outcome.label.starts_with("Anonymous Player #"));
    assert_eq!(outcome.participants_anonymized, 1, "Ada's roster row");
    assert!(outcome.tournament_ids.contains(&tid));
    assert_eq!(snapshot(&store, &tid).participants.iter().find(|p| p.id == ada.id.as_str()).unwrap().display_name, outcome.label);
    assert!(audit(&store, &tid).iter().any(|e| e.action == "REGULAR_FORGOTTEN"));
}

// ---------------------------------------------------------------------------
// AC-R1 / PG6 - leave severs the pass immediately
// ---------------------------------------------------------------------------

#[test]
fn leave_clear_pass_revokes_session_immediately() {
    let store = mem();
    let (tid, players) = started_four(&store);
    // An unredeemed pass exists; leaving severs it together with the session.
    let code = store.mint_recovery_token(&tid, &players[0].id).unwrap();
    let before = revision(&store, &tid);
    let audits = audit(&store, &tid).len();
    store.leave_tournament(&tid, &players[0].id).expect("leave");
    assert!(matches!(store.resolve_participant_session(&tid, &players[0].token), Err(StoreError::SessionInvalid)), "session revoked at once");
    assert!(matches!(store.redeem_recovery_token(&code), Err(StoreError::RecoveryUnavailable)), "unredeemed pass revoked at once");
    let counts = store.credential_counts(&tid).unwrap();
    assert_eq!(counts.participant_sessions, 3, "only the leaver's session is gone");
    assert_eq!(counts.recovery_tokens, 0);
    // B12: the roster row, the revision and the audit log are untouched.
    assert_eq!(snapshot(&store, &tid).participants.iter().find(|p| p.id == players[0].id.as_str()).unwrap().status, hb_core::domain::ParticipantStatus::Active);
    assert_eq!(revision(&store, &tid), before);
    assert_eq!(audit(&store, &tid).len(), audits);
    // Conclusion still purges everything that remains.
    store.conclude_tournament(&tid).unwrap();
    assert_eq!(store.credential_counts(&tid).unwrap().participant_sessions, 0);
    for p in &players[1..] {
        assert!(matches!(store.resolve_participant_session(&tid, &p.token), Err(StoreError::SessionInvalid)));
    }
}

// ---------------------------------------------------------------------------
// Audit append-only + MATCH_OVERRIDE requires a reason
// ---------------------------------------------------------------------------

#[test]
fn audit_events_are_append_only_and_match_override_requires_reason() {
    let (_dir, store, db) = file();
    let (tid, players) = started_four(&store);
    let conn = raw(&db);
    // Append-only by trigger: no UPDATE, no DELETE - even with raw SQL.
    assert!(conn.execute("UPDATE audit_events SET action = 'X' WHERE id = 1", []).is_err());
    assert!(conn.execute("DELETE FROM audit_events WHERE id = 1", []).is_err());
    drop(conn);
    let snap = snapshot(&store, &tid);
    let m0 = open_matches(&snap, 1)[0].clone();
    let s = seats(&snap, &m0);
    let before = revision(&store, &tid);
    let audits = audit(&store, &tid).len();
    // A blank reason is refused before anything is written.
    assert!(matches!(store.override_match_result(&tid, &m0, &s[0], "   ", None), Err(StoreError::DomainValidation(_))));
    assert_eq!(match_of(&snapshot(&store, &tid), &m0).status, MatchStatus::Open);
    assert_eq!(revision(&store, &tid), before);
    assert_eq!(audit(&store, &tid).len(), audits);
    // A reason is stored on the MATCH_OVERRIDE row (the schema enforces it too).
    store.override_match_result(&tid, &m0, &s[0], "scoreboard misread at table 1", None).expect("override");
    let row = audit(&store, &tid).into_iter().find(|e| e.action == "MATCH_OVERRIDE").expect("override audited");
    assert_eq!(row.reason.as_deref(), Some("scoreboard misread at table 1"));
    assert_eq!(row.actor_type, "ORGANIZER");
    assert_eq!(row.detail["winner_id"], s[0].as_str());
    assert_eq!(row.detail["previous_status"], "OPEN");
    let _ = players;
    // The DB CHECK backs the rule: a reasonless MATCH_OVERRIDE cannot be inserted.
    let conn = raw(&db);
    assert!(conn
        .execute("INSERT INTO audit_events (tournament_id, occurred_at, actor_type, action, detail_json) VALUES (?1, 1, 'ORGANIZER', 'MATCH_OVERRIDE', '{}')", [&tid])
        .is_err());
}