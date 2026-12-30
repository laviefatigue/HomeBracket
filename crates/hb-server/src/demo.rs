use hb_core::domain::{Format, MatchStatus, ParticipantId, RoundStatus};
use hb_core::dto::ParticipantView;
use hb_store::{CreatePresetParams, CreateTournamentParams, Store, StoreError};
use serde::Serialize;

pub const DEMO_PASSCODE: &str = "demo-organizer-2026";
#[derive(Clone, Debug, Serialize)]
pub struct DemoSeedSummary {
    pub lobby_id: String,
    pub live_id: String,
    pub past_id: String,
    pub knockout_id: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct SimulateReportsOutcome {
    pub summary: String,
    pub actions: Vec<String>,
    pub revision: u64,
    pub completed_at: Option<i64>,
}
fn report(
    store: &Store,
    tid: &str,
    mid: &str,
    caller: &str,
    winner: &str,
) -> Result<(), StoreError> {
    store.submit_match_result(
        tid,
        mid,
        &ParticipantId::new(caller),
        &ParticipantId::new(winner),
        None,
    )?;
    Ok(())
}
fn add(store: &Store, tid: &str, names: &[&str]) -> Result<(), StoreError> {
    for n in names {
        store.join_tournament(tid, n)?;
    }
    Ok(())
}
pub fn seed_demo_store(store: &Store, passcode: &str) -> Result<DemoSeedSummary, StoreError> {
    store.set_admin_passcode(passcode)?;
    store.set_setting("controller_display_name", "HomeBracket Demo Shop")?;
    for (name, tag) in [
        ("Friday Night Swiss", "FRIDAY"),
        ("Store Championship", "CHAMPIONSHIP"),
    ] {
        store.create_preset(CreatePresetParams {
            name: name.into(),
            format: Format::SwissTopCut,
            swiss_rounds: Some(4),
            top_cut_size: Some(4),
            tables_count: Some(8),
            series_tag: Some(tag.into()),
        })?;
    }
    let lobby = store.create_tournament(CreateTournamentParams {
        name: "Friday Night Swiss".into(),
        series_tag: Some("FRIDAY".into()),
        format: Some(Format::SwissTopCut),
        round_count: Some(4),
        top_cut_size: Some(4),
        tables_count: Some(8),
        max_participants: None,
        preset_id: None,
        pin_to_tv: false,
    })?;
    add(store, &lobby.id, &["Maya", "Sam", "Rin", "Diego", "Ada"])?;
    for n in ["Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June"] {
        store.record_attendance(n, &lobby.id, None)?;
    }
    let live = store.create_tournament(CreateTournamentParams {
        name: "Store Championship".into(),
        series_tag: Some("CHAMPIONSHIP".into()),
        format: Some(Format::SwissTopCut),
        round_count: Some(4),
        top_cut_size: Some(4),
        tables_count: Some(8),
        max_participants: None,
        preset_id: None,
        pin_to_tv: false,
    })?;
    add(
        store,
        &live.id,
        &[
            "Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June", "Pax", "Nora",
        ],
    )?;
    store.start_tournament(&live.id, Some(2026))?;
    let s = store.get_snapshot(&live.id, None)?;
    for m in &s.rounds[0].matches {
        if m.seats.len() == 2 {
            let a = &m.seats[0].participant_id;
            let b = &m.seats[1].participant_id;
            report(store, &live.id, &m.id, a, a)?;
            report(store, &live.id, &m.id, b, a)?;
        }
    }
    let s = store.get_snapshot(&live.id, None)?;
    let r = s
        .rounds
        .iter()
        .find(|r| r.status == RoundStatus::Active && r.number == 2)
        .ok_or(StoreError::RoundNotComplete)?;
    let pairs: Vec<_> = r.matches.iter().filter(|m| m.seats.len() == 2).collect();
    for (i, m) in pairs.iter().enumerate() {
        let a = &m.seats[0].participant_id;
        let b = &m.seats[1].participant_id;
        match i {
            0 => {}
            1 => report(store, &live.id, &m.id, a, a)?,
            2 => {
                report(store, &live.id, &m.id, a, a)?;
                report(store, &live.id, &m.id, b, b)?;
            }
            _ => {
                report(store, &live.id, &m.id, a, a)?;
                report(store, &live.id, &m.id, b, a)?;
            }
        }
    }
    store.pin_tv(&live.id)?;
    let past = store.create_tournament(CreateTournamentParams {
        name: "Summer Showdown".into(),
        series_tag: Some("SUMMER".into()),
        format: Some(Format::SingleElimination),
        round_count: None,
        top_cut_size: None,
        tables_count: None,
        max_participants: None,
        preset_id: None,
        pin_to_tv: false,
    })?;
    add(store, &past.id, &["Zara", "Milo", "Cleo", "Taro"])?;
    store.start_tournament(&past.id, Some(77))?;
    loop {
        let s = store.get_snapshot(&past.id, None)?;
        if s.tournament.state == hb_core::domain::TournamentStatus::Completed {
            break;
        }
        let Some(r) = s.rounds.iter().find(|r| r.status == RoundStatus::Active) else {
            break;
        };
        let ms: Vec<_> = r
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open && m.seats.len() == 2)
            .collect();
        if ms.is_empty() {
            break;
        }
        for m in ms {
            let a = &m.seats[0].participant_id;
            let b = &m.seats[1].participant_id;
            report(store, &past.id, &m.id, a, a)?;
            report(store, &past.id, &m.id, b, a)?;
        }
    }
    let knockout = store.create_tournament(CreateTournamentParams {
        name: "Holiday Knockout".into(),
        series_tag: Some("HOLIDAY".into()),
        format: Some(Format::SingleElimination),
        round_count: None,
        top_cut_size: None,
        tables_count: Some(4),
        max_participants: None,
        preset_id: None,
        pin_to_tv: false,
    })?;
    add(
        store,
        &knockout.id,
        &["Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June", "Pax"],
    )?;
    store.start_tournament(&knockout.id, Some(2025))?;
    let ko = store.get_snapshot(&knockout.id, None)?;
    let quarterfinals = ko
        .rounds
        .iter()
        .find(|r| r.number == 1)
        .ok_or(StoreError::RoundNotComplete)?;
    for m in &quarterfinals.matches {
        let seat = |slot: u8| {
            m.seats
                .iter()
                .find(|s| s.slot == slot)
                .map(|s| s.participant_id.as_str())
        };
        let (Some(a), Some(b)) = (seat(0), seat(1)) else {
            continue;
        };
        match m.match_index {
            // Block A top: both players agree seat 0 wins -> advances to SF 0 slot 0.
            0 => {
                report(store, &knockout.id, &m.id, a, a)?;
                report(store, &knockout.id, &m.id, b, a)?;
            }
            // Block A bottom: seat 0 reports only -> PENDING_CONFIRM (1/2).
            1 => report(store, &knockout.id, &m.id, a, a)?,
            // Block B top: upset, both players agree seat 1 wins -> advances to SF 1 slot 0.
            2 => {
                report(store, &knockout.id, &m.id, a, b)?;
                report(store, &knockout.id, &m.id, b, b)?;
            }
            // Block B bottom: left OPEN, in play on table 4.
            _ => {}
        }
    }
    Ok(DemoSeedSummary {
        lobby_id: lobby.id,
        live_id: live.id,
        past_id: past.id,
        knockout_id: knockout.id,
    })
}
/// Build a fresh in-memory demo store and atomically swap its connection into
/// `target` only after `seed` succeeds. If `seed` returns an error the fresh
/// store is dropped and `target` is left 100% untouched.
pub fn reset_demo_store_with<F, T>(target: &Store, seed: F) -> Result<T, StoreError>
where
    F: FnOnce(&Store) -> Result<T, StoreError>,
{
    let fresh = Store::open_in_memory()?;
    let out = seed(&fresh)?;
    target.swap_connection(fresh);
    Ok(out)
}

/// Atomically reseed the demo store and mint the fresh organizer session on
/// the replacement connection before it is swapped in, so a concurrent reset
/// can never hand back a cookie for a connection that was discarded.
pub fn reset_demo_store_atomic(
    target: &Store,
    passcode: &str,
) -> Result<(DemoSeedSummary, String), StoreError> {
    reset_demo_store_with(target, |fresh| {
        let seed = seed_demo_store(fresh, passcode)?;
        let token = fresh.create_admin_session(passcode)?;
        Ok((seed, token))
    })
}
pub fn simulate_walk_in(store: &Store, tid: &str) -> Result<(ParticipantView, u64), StoreError> {
    let names = [
        "Kofi", "June", "Pax", "Nora", "Taro", "Cleo", "Soren", "Vesper", "Milo", "Zara", "Bram",
        "Iris", "Elias", "Juno", "Theo", "Lina",
    ];
    let s = store.get_snapshot(tid, None)?;
    let name = names
        .iter()
        .find(|n| {
            !s.participants
                .iter()
                .any(|p| p.display_name.eq_ignore_ascii_case(n))
        })
        .copied()
        .map(str::to_string)
        .unwrap_or_else(|| format!("Walk-In #{}", s.participants.len() + 1));
    let p = store.join_tournament(tid, &name)?.participant;
    let rev = store.get_tournament(tid)?.revision;
    Ok((p, rev))
}
pub fn simulate_player_reports(
    store: &Store,
    tid: &str,
) -> Result<SimulateReportsOutcome, StoreError> {
    let before = store.get_tournament(tid)?;
    if before.state != hb_core::domain::TournamentStatus::InProgress {
        return Err(StoreError::InvalidState("tournament is not in progress"));
    }
    let s = store.get_snapshot(tid, None)?;
    let r = s
        .rounds
        .iter()
        .find(|r| r.status == RoundStatus::Active)
        .ok_or(StoreError::RoundNotComplete)?;
    let mut open: Vec<_> = r
        .matches
        .iter()
        .filter(|m| m.status == MatchStatus::Open && m.seats.len() == 2)
        .collect();
    let mut pending: Vec<_> = r
        .matches
        .iter()
        .filter(|m| m.status == MatchStatus::PendingConfirm && m.seats.len() == 2)
        .collect();
    let disputes = r
        .matches
        .iter()
        .filter(|m| m.status == MatchStatus::Disputed)
        .count();
    let mut actions = Vec::new();
    if !open.is_empty() && !pending.is_empty() {
        let m = open.remove(0);
        let a = &m.seats[0].participant_id;
        report(store, tid, &m.id, a, a)?;
        actions.push("Submitted a first player report".into());
        let m = pending.remove(0);
        let a = &m.seats[0].participant_id;
        let b = &m.seats[1].participant_id;
        report(store, tid, &m.id, b, if disputes == 0 { b } else { a })?;
        actions.push(
            if disputes == 0 {
                "Created a live dispute"
            } else {
                "Confirmed a pending result"
            }
            .into(),
        );
    } else if !open.is_empty() {
        let m = open.remove(0);
        let a = &m.seats[0].participant_id;
        let b = &m.seats[1].participant_id;
        report(store, tid, &m.id, a, a)?;
        report(store, tid, &m.id, b, a)?;
        actions.push("Dual-confirmed a match".into());
        if let Some(n) = open.first() {
            let a = &n.seats[0].participant_id;
            report(store, tid, &n.id, a, a)?;
            actions.push("Started a second match report".into());
        }
    } else if let Some(m) = pending.first() {
        let a = &m.seats[0].participant_id;
        let b = &m.seats[1].participant_id;
        report(store, tid, &m.id, b, a)?;
        actions.push("Confirmed a pending result".into());
    } else {
        return Ok(SimulateReportsOutcome {
            summary: "Resolve remaining dispute(s) in Match Inspector to advance".into(),
            actions,
            revision: before.revision,
            completed_at: None,
        });
    }
    let after = store.get_tournament(tid)?;
    Ok(SimulateReportsOutcome {
        summary: "Player reports simulated".into(),
        actions,
        revision: after.revision,
        completed_at: after.completed_at,
    })
}
