//! Store-level regressions for the M1 audit blockers (B1, B11): every joined
//! player is ACTIVE immediately, a dropped pre-advanced seat forfeits cleanly
//! when its round activates, and fewer than two ACTIVE entrants concludes +
//! purges atomically.

use hb_core::domain::{Format, MatchStatus, ParticipantId, ResolvedBy, RoundStatus, TournamentStatus};
use hb_core::dto::{MatchView, TournamentSnapshot};
use hb_store::{CreateTournamentParams, Store, StoreError};

fn mem() -> Store {
    Store::open_in_memory().unwrap()
}

fn join(store: &Store, tid: &str, name: &str) -> ParticipantId {
    ParticipantId::new(store.join_tournament(tid, name).expect("join").participant.id)
}

fn snapshot(store: &Store, tid: &str) -> TournamentSnapshot {
    store.get_snapshot(tid, None).unwrap()
}

fn round<'a>(snap: &'a TournamentSnapshot, number: u32) -> &'a hb_core::dto::RoundView {
    snap.rounds.iter().find(|r| r.number == number).unwrap()
}

fn match_by_index<'a>(snap: &'a TournamentSnapshot, round_number: u32, index: u32) -> &'a MatchView {
    round(snap, round_number).matches.iter().find(|m| m.match_index == index).unwrap()
}

fn confirm(store: &Store, tid: &str, mid: &str, winner: &ParticipantId) {
    let snap = snapshot(store, tid);
    let seats: Vec<ParticipantId> = snap
        .rounds.iter().flat_map(|r| r.matches.iter()).find(|m| m.id == mid).unwrap()
        .seats.iter().map(|s| ParticipantId::new(s.participant_id.clone())).collect();
    let loser = seats.iter().find(|s| s.as_str() != winner.as_str()).unwrap();
    store.submit_match_result(tid, mid, loser, winner, None).expect("vote");
    store.submit_match_result(tid, mid, winner, winner, None).expect("agree");
}

fn audit_actions(store: &Store, tid: &str) -> Vec<String> {
    store.list_audit_events(tid).unwrap().into_iter().map(|e| e.action).collect()
}

/// Eight-player single elimination, started: quarter-finals (4), semis (2), final (1).
fn started_eight(store: &Store) -> (String, Vec<ParticipantId>) {
    let tid = store
        .create_tournament(CreateTournamentParams {
            name: "Knockout Eight".into(),
            format: Some(Format::SingleElimination),
            ..Default::default()
        })
        .unwrap()
        .id;
    let players: Vec<ParticipantId> = ["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"].iter().map(|n| join(store, &tid, n)).collect();
    store.start_tournament(&tid, None).unwrap();
    (tid, players)
}

// ---------------------------------------------------------------------------
// B1 - ACTIVE from join: Start, Drop and the Recovery QR work immediately
// ---------------------------------------------------------------------------

#[test]
fn b1_joined_participants_are_active_immediately() {
    let store = mem();
    let tid = store
        .create_tournament(CreateTournamentParams { name: "Lobby".into(), round_count: Some(2), ..Default::default() })
        .unwrap()
        .id;
    let a = join(&store, &tid, "Ada");
    let b = join(&store, &tid, "Bo");
    for p in snapshot(&store, &tid).participants {
        assert_eq!(p.status, hb_core::domain::ParticipantStatus::Active, "never REGISTERED (spec:279)");
    }
    // Organizer Drop and Recovery QR are possible BEFORE start on joined players.
    store.mint_recovery_token(&tid, &b).expect("recovery QR on a freshly joined player");
    let dropped = store.drop_participant(&tid, &b).expect("drop on a freshly joined player");
    assert_eq!(dropped.status, hb_core::domain::ParticipantStatus::Dropped);
    let c = join(&store, &tid, "Cy");
    // Start accepts ACTIVE participants (and upgrades any legacy REGISTERED row).
    let summary = store.start_tournament(&tid, None).expect("start");
    assert_eq!(summary.state, TournamentStatus::InProgress);
    let snap = snapshot(&store, &tid);
    assert_eq!(snap.participants.iter().filter(|p| p.status == hb_core::domain::ParticipantStatus::Active).count(), 2);
    // Counter check-in in LOBBY is ACTIVE too.
    let lobby = store
        .create_tournament(CreateTournamentParams { name: "Lobby Two".into(), round_count: Some(2), ..Default::default() })
        .unwrap()
        .id;
    let checkin = store.counter_checkin_by_name(&lobby, "Dee", true).expect("counter check-in");
    assert_eq!(checkin.participant.status, hb_core::domain::ParticipantStatus::Active);
    let _ = (a, c);
}

// ---------------------------------------------------------------------------
// B11 - a dropped pre-advanced seat forfeits when its round activates
// ---------------------------------------------------------------------------

#[test]
fn b11_dropped_semifinalist_forfeits_cleanly_when_the_round_activates() {
    let store = mem();
    let (tid, players) = started_eight(&store);
    let snap = snapshot(&store, &tid);
    // Seed order 1..8 pairs 1v8, 4v5, 2v7, 3v6 (board order); take the matches as laid out.
    let qf: Vec<String> = round(&snap, 1).matches.iter().map(|m| m.id.clone()).collect();
    // Complete the two quarter-finals that feed semi 0: winners advance into a SCHEDULED round.
    let w0 = match_by_index(&snap, 1, 0).seats[0].participant_id.clone();
    let w1 = match_by_index(&snap, 1, 1).seats[0].participant_id.clone();
    confirm(&store, &tid, &qf[0], &ParticipantId::new(w0.clone()));
    confirm(&store, &tid, &qf[1], &ParticipantId::new(w1.clone()));
    let after = snapshot(&store, &tid);
    assert_eq!(round(&after, 2).status, RoundStatus::Scheduled, "semis wait for the other quarter-finals");
    let semi0 = round(&after, 2).matches.iter().find(|m| m.seats.len() == 2).expect("semi 0 has both seats").id.clone();
    // Drop one semifinalist BEFORE the semi is active: no forfeit yet (nothing is playable).
    let dropped = ParticipantId::new(w1.clone());
    store.drop_participant(&tid, &dropped).expect("drop");
    assert!(!audit_actions(&store, &tid).contains(&"FORFEIT_AWARDED".to_string()), "no forfeit while the round is SCHEDULED");
    assert_eq!(store.get_tournament(&tid).unwrap().state, TournamentStatus::InProgress);

    // Complete the remaining quarter-finals: the semis activate and the dropped seat
    // settles as a forfeit - the live semifinalist advances straight into the final.
    for index in [2usize, 3] {
        let snap = snapshot(&store, &tid);
        let mid = round(&snap, 1).matches.iter().find(|m| m.status == MatchStatus::Open && m.match_index == index as u32).unwrap().id.clone();
        let winner = match_by_index(&snap, 1, index as u32).seats[0].participant_id.clone();
        confirm(&store, &tid, &mid, &ParticipantId::new(winner));
    }
    let live = snapshot(&store, &tid);
    assert_eq!(store.get_tournament(&tid).unwrap().state, TournamentStatus::InProgress);
    assert_eq!(round(&live, 2).status, RoundStatus::Active);
    let settled = live.rounds[1].matches.iter().find(|m| m.id == semi0).unwrap();
    assert_eq!(settled.status, MatchStatus::Confirmed);
    assert_eq!(settled.resolved_by, Some(ResolvedBy::AdminOverride));
    assert_eq!(settled.winner_id.as_deref(), Some(w0.as_str()), "the live player wins the forfeit");
    assert!(settled.table_number.is_none(), "a settled match takes no table");
    let forfeits = store.list_audit_events(&tid).unwrap().into_iter().filter(|e| e.action == "FORFEIT_AWARDED").collect::<Vec<_>>();
    assert!(forbits_cause(&forfeits, dropped.as_str()), "FORFEIT_AWARDED names the dropped semifinalist");
    // The other semi is OPEN at table 1; the final is SCHEDULED with exactly one seat (the forfeit winner).
    let other = live.rounds[1].matches.iter().find(|m| m.status == MatchStatus::Open).expect("the other semi is playable");
    assert_eq!(other.table_number, Some(1));
    let final_match = round(&live, 3).matches[0].clone();
    assert_eq!(final_match.status, MatchStatus::Scheduled);
    assert_eq!(final_match.seats.len(), 1);
    assert_eq!(final_match.seats[0].participant_id, w0, "pre-advanced into the final");

    // The bracket plays on to a clean conclusion.
    let winner = ParticipantId::new(other.seats[0].participant_id.clone());
    confirm(&store, &tid, &other.id, &winner);
    let live = snapshot(&store, &tid);
    assert_eq!(round(&live, 3).status, RoundStatus::Active);
    assert_eq!(round(&live, 3).matches[0].seats.len(), 2, "the final is fully seated");
    confirm(&store, &tid, &final_match.id, &ParticipantId::new(w0));
    let summary = store.get_tournament(&tid).unwrap();
    assert_eq!(summary.state, TournamentStatus::Completed);
    assert_eq!(store.credential_counts(&tid).unwrap().participant_sessions, 0);
    let _ = players;
}

fn forbits_cause(forfeits: &[hb_core::dto::AuditEventView], dropped: &str) -> bool {
    forfeits.iter().any(|e| e.detail["dropped_participant_id"] == dropped && e.detail["cause"] == "DROPPED_BEFORE_ROUND")
}

// ---------------------------------------------------------------------------
// B11 - fewer than two ACTIVE entrants concludes + purges (C5)
// ---------------------------------------------------------------------------

/// Drive drops until one ACTIVE player remains and assert the invariant from the
/// outside: COMPLETED + credential purge in the drop's own transaction, every
/// remaining match terminal, one TOURNAMENT_AUTO_COMPLETED row, the survivor
/// ranked first.
fn assert_concludes_to_survivor(store: &Store, tid: &str, survivor: &ParticipantId) {
    let summary = store.get_tournament(tid).unwrap();
    assert_eq!(summary.state, TournamentStatus::Completed, "fewer than two active auto-completes");
    assert_eq!(summary.completed_at, summary.credential_purged_at, "conclusion and purge share one transaction");
    let counts = store.credential_counts(tid).unwrap();
    assert_eq!((counts.participant_sessions, counts.recovery_tokens), (0, 0), "every credential purged");
    let live = snapshot(store, tid);
    assert!(live.rounds.iter().flat_map(|r| r.matches.iter()).all(|m| m.status != MatchStatus::Open), "no match left OPEN");
    let actions = audit_actions(store, tid);
    assert_eq!(actions.iter().filter(|a| *a == "TOURNAMENT_AUTO_COMPLETED").count(), 1, "{actions:?}");
    assert!(!actions.contains(&"TOURNAMENT_CONCLUDED".to_string()), "a system completion, not an organizer conclude");
    assert_eq!(live.standings[0].participant_id, survivor.as_str(), "the last player standing is the champion");
    assert_eq!(live.standings[0].rank, 1);
    assert!(matches!(store.mint_recovery_token(tid, survivor), Err(StoreError::InvalidState(_))), "completed events issue no QR");
}

#[test]
fn b11_fewer_than_two_active_participants_concludes_and_purges() {
    // Swiss: every drop forfeits the dropped player's seat; the event concludes
    // the moment a single ACTIVE entrant remains, whatever round is running.
    let store = mem();
    let tid = store
        .create_tournament(CreateTournamentParams { name: "Swiss Fade".into(), round_count: Some(3), ..Default::default() })
        .unwrap()
        .id;
    let players: Vec<ParticipantId> = ["P1", "P2", "P3", "P4"].iter().map(|n| join(&store, &tid, n)).collect();
    store.start_tournament(&tid, None).unwrap();
    for dropped in &players[..3] {
        let before = store.get_tournament(&tid).unwrap();
        store.drop_participant(&tid, dropped).expect("drop");
        let after = store.get_tournament(&tid).unwrap();
        assert!(after.revision > before.revision, "a drop is a public mutation");
    }
    assert_concludes_to_survivor(&store, &tid, &players[3]);
    // The completed event answers 200 idempotent re-conclude and refuses further drops' QRs.
    store.conclude_tournament(&tid).expect("idempotent");

    // Elimination: both semifinalists of one side are dropped while their semi is
    // SCHEDULED. When the quarter-finals complete, that semi settles as VOIDED, the
    // other semi is played, and the final becomes a BYE for the survivor.
    let store = mem();
    let (tid, _players) = started_eight(&store);
    let snap = snapshot(&store, &tid);
    let qf: Vec<String> = round(&snap, 1).matches.iter().map(|m| m.id.clone()).collect();
    let w0 = ParticipantId::new(match_by_index(&snap, 1, 0).seats[0].participant_id.clone());
    let w1 = ParticipantId::new(match_by_index(&snap, 1, 1).seats[0].participant_id.clone());
    let l0 = ParticipantId::new(match_by_index(&snap, 1, 0).seats[1].participant_id.clone());
    let l1 = ParticipantId::new(match_by_index(&snap, 1, 1).seats[1].participant_id.clone());
    confirm(&store, &tid, &qf[0], &w0);
    confirm(&store, &tid, &qf[1], &w1);
    // Drop both pre-advanced semifinalists and both quarter-final losers: no forfeit
    // is possible (nothing playable), the event stays IN_PROGRESS with four active.
    for p in [&w0, &w1, &l0, &l1] {
        store.drop_participant(&tid, p).expect("drop");
        assert_eq!(store.get_tournament(&tid).unwrap().state, TournamentStatus::InProgress);
    }
    assert!(!audit_actions(&store, &tid).contains(&"FORFEIT_AWARDED".to_string()));
    // Complete the other two quarter-finals: the semis activate, the all-dropped
    // semi is VOIDED, the other is OPEN; two active players remain.
    let snap = snapshot(&store, &tid);
    let mut survivors: Vec<ParticipantId> = Vec::new();
    for index in [2u32, 3] {
        let mid = round(&snap, 1).matches.iter().find(|m| m.status == MatchStatus::Open && m.match_index == index).unwrap().id.clone();
        let winner = ParticipantId::new(match_by_index(&snap, 1, index).seats[0].participant_id.clone());
        confirm(&store, &tid, &mid, &winner);
        survivors.push(winner);
    }
    let live = snapshot(&store, &tid);
    assert_eq!(round(&live, 2).status, RoundStatus::Active);
    assert_eq!(live.rounds[1].matches.iter().filter(|m| m.status == MatchStatus::Voided).count(), 1, "the all-dropped semi is VOIDED");
    assert_eq!(live.rounds[1].matches.iter().filter(|m| m.status == MatchStatus::Open).count(), 1);
    assert_eq!(store.get_tournament(&tid).unwrap().state, TournamentStatus::InProgress);
    // The last drop takes it to one ACTIVE entrant: the remaining semi forfeits, the
    // final becomes a system BYE, and the event concludes + purges.
    store.drop_participant(&tid, &survivors[0]).expect("drop");
    assert_concludes_to_survivor(&store, &tid, &survivors[1]);
    let live = snapshot(&store, &tid);
    let final_match = round(&live, 3).matches[0].clone();
    assert_eq!(final_match.status, MatchStatus::Bye, "an unplayable final settles as a BYE for the survivor");
    assert_eq!(final_match.winner_id.as_deref(), Some(survivors[1].as_str()));
}

