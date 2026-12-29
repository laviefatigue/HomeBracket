//! The pluggable PairingEngine trait and the two Wave 1 engines.
//!
//! Contract (02-architecture-spec.md section 4, amended by rulings C1/C3/C5/C6/C15): engines are
//! pure and deterministic — same EngineContext + same outcomes yield byte-identical plans. No
//! RNG, no clock, no I/O. Adding Double Elimination or Round Robin later means adding another
//! trait implementation; nothing else changes.
//!
//! - SwissTopCutEngine: seed-ordered round 1 (top half vs bottom half), rank-ordered backtracking
//!   rematch-avoidance afterwards, BYE to the lowest-ranked eligible entrant without a prior BYE,
//!   top cut auto-clamped to the largest power of two <= min(configured, active) (>= 2, C5) and
//!   seeded with the balanced serpentine order so #1 and #2 only meet in the final (C15).
//! - SingleEliminationEngine: next_power_of_two field, standard serpentine seeding (1vN, 1v8 /
//!   4v5 / 2v7 / 3v6), round-1 BYEs to the top seeds with auto-advance into round-2 slots, and
//!   the full tree pre-wired with next match and slot.

use serde::{Deserialize, Serialize};

use crate::domain::{
    EngineContext, Format, MatchId, MatchRecord, MatchStatus, ParticipantId, ParticipantStatus,
    ResolvedBy, RoundStage, SeatPlan,
};
use crate::standings::{elimination_placement_standings, swiss_standings, Standing};

// ---------------------------------------------------------------------------
// Format configuration and resolution
// ---------------------------------------------------------------------------

/// Per-format configuration supplied by the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FormatConfig {
    SwissTopCut {
        /// Configured Swiss rounds (1..=16) or None for the default of ceil(log2 N).
        swiss_rounds: Option<u32>,
        /// Configured top cut: 2, 4 or 8; None or Some(0) means no top cut.
        top_cut_size: Option<u32>,
    },
    SingleElimination,
}

impl FormatConfig {
    /// The configured top cut restricted to the legal values (None / 0 = no top cut).
    pub fn top_cut(&self) -> Option<u32> {
        match self {
            FormatConfig::SwissTopCut { top_cut_size, .. } => top_cut_size.filter(|t| *t >= 2),
            FormatConfig::SingleElimination => None,
        }
    }

    pub fn swiss_rounds(&self) -> Option<u32> {
        match self {
            FormatConfig::SwissTopCut { swiss_rounds, .. } => *swiss_rounds,
            FormatConfig::SingleElimination => None,
        }
    }
}

/// The resolved shape of a tournament once entrant count is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedFormat {
    /// Total rounds the engine generates (Swiss regular rounds; elim log2 field).
    pub round_count: u32,
    /// Effective configured top cut (2/4/8) for Swiss; None otherwise.
    pub top_cut_size: Option<u32>,
    /// next power of two for elimination formats (single elim field; None for Swiss).
    pub field_size: Option<u32>,
}

/// Engine refusals. hb-server maps these onto the canonical HTTP error codes.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    #[error("insufficient active participants: need at least {minimum}, have {actual}")]
    InsufficientParticipants { minimum: u32, actual: usize },
    #[error("invalid format configuration: {0}")]
    InvalidConfig(String),
    #[error("unknown match {0}")]
    UnknownMatch(MatchId),
    #[error("match {0} is already resolved and can never transition again")]
    AlreadyResolved(MatchId),
    #[error("match {0} is scheduled for a future round and is not reportable")]
    MatchNotResolvable(MatchId),
    #[error("winner {0} is not seated in match {1}")]
    WinnerNotSeated(ParticipantId, MatchId),
    #[error("invalid confirmed outcome: {0}")]
    InvalidOutcome(String),
}

// ---------------------------------------------------------------------------
// Plans and effects (the engine's only outputs)
// ---------------------------------------------------------------------------

/// A planned round. Tree plans are ordered final round first so the store can insert rounds
/// (and their next_match_id targets) in plan order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundPlan {
    pub round_number: u32,
    pub stage: RoundStage,
    /// Set when backtracking could not avoid a rematch (audit ROUND_FORCED_REMATCH).
    pub forced_rematch: bool,
    pub matches: Vec<MatchPlan>,
}

/// A planned match; the store assigns ids, statuses (OPEN in the active round, SCHEDULED for
/// future rounds, BYE for planned_bye) and persists next links.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchPlan {
    /// 0-based within the round; also board order.
    pub match_index: u32,
    /// Some(1..k) for playable matches in an ACTIVE round; None for BYEs and future rounds.
    pub table_number: Option<u32>,
    pub seats: Vec<SeatPlan>,
    /// Elimination / top-cut tree link by (round number, match index, slot).
    pub next_match: Option<NextMatchPlan>,
    /// Planned BYE: one seat, winner fixed, created as a BYE match.
    pub planned_bye: Option<PlannedBye>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextMatchPlan {
    pub round_number: u32,
    pub match_index: u32,
    /// 0 or 1.
    pub slot: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedBye {
    pub winner_id: ParticipantId,
}

/// A confirmed result presented to validate_result (dual confirm, admin override or forfeit;
/// C3 has no ADMIN_FORFEIT - drop-forfeits are ADMIN_OVERRIDE plus the audit action).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedOutcome {
    pub match_id: MatchId,
    pub round_number: u32,
    pub stage: RoundStage,
    pub match_index: u32,
    pub seats: Vec<SeatPlan>,
    pub winner_id: ParticipantId,
    pub source: ResolvedBy,
    pub next_match_id: Option<MatchId>,
    pub next_slot: Option<u8>,
}

/// What the store must apply for a confirmed result, in its transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultEffect {
    /// Elimination / top cut: the winner fills exactly next_match_id / next_slot.
    pub advancement: Option<Advancement>,
    pub round_complete: bool,
    /// e.g. Some(TOP_CUT) once the final Swiss round completes with a top cut configured.
    pub next_stage: Option<RoundStage>,
    pub tournament_complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advancement {
    pub from_match_id: MatchId,
    pub winner_id: ParticipantId,
    pub to_match_id: MatchId,
    pub to_slot: u8,
}

/// The pluggable pairing trait. Implementations are zero-sized and hold no state; the store
/// selects one per Format and never persists engine state (Double Elimination / Round Robin
/// slot in here later without schema or state machine changes).
pub trait PairingEngine: Send + Sync {
    fn format(&self) -> Format;

    fn validate_config(&self, config: &FormatConfig, entrant_count: Option<usize>) -> Result<(), EngineError>;

    fn resolve(&self, config: &FormatConfig, entrant_count: usize) -> Result<ResolvedFormat, EngineError>;

    fn plan_initial(&self, ctx: &EngineContext, config: &FormatConfig) -> Result<Vec<RoundPlan>, EngineError>;

    /// Called by the store when a round completes. Ok(None) means the tournament is complete
    /// (no next round, no top cut) or nothing is owed (elimination trees are pre-wired).
    fn plan_next(&self, ctx: &EngineContext, config: &FormatConfig) -> Result<Option<Vec<RoundPlan>>, EngineError>;

    fn validate_result(
        &self,
        ctx: &EngineContext,
        config: &FormatConfig,
        outcome: &ConfirmedOutcome,
    ) -> Result<ResultEffect, EngineError>;

    fn standings(&self, ctx: &EngineContext, config: &FormatConfig) -> Vec<Standing>;

    fn is_complete(&self, ctx: &EngineContext, config: &FormatConfig) -> bool;

    fn champion(&self, ctx: &EngineContext, config: &FormatConfig) -> Option<ParticipantId>;
}

// ---------------------------------------------------------------------------
// Bracket helpers shared by both engines (C15 serpentine seeding)
// ---------------------------------------------------------------------------

/// Default Swiss rounds (02 section 4.3): 1 for N <= 2, 2 for N <= 4, else ceil(log2 N).
pub fn default_swiss_rounds(entrant_count: usize) -> u32 {
    match entrant_count {
        0..=2 => 1,
        3..=4 => 2,
        n => n.next_power_of_two().trailing_zeros() as u32,
    }
}

/// Smallest power of two >= n (2..=256 entrants => 2..=256 field).
pub fn next_power_of_two(n: u32) -> u32 {
    if n <= 2 {
        2
    } else {
        n.next_power_of_two()
    }
}

/// C5 auto-clamp: the effective top cut is the largest power of two <=
/// min(configured, active_participants), at least 2. None when fewer than 2 participants
/// remain (the tournament auto-completes instead of pairing).
pub fn effective_top_cut(configured: u32, active_participants: usize) -> Option<u32> {
    if active_participants < 2 || configured < 2 {
        return None;
    }
    let cap = (configured as usize).min(active_participants) as u32;
    let mut cut = cap.next_power_of_two();
    if cut > cap {
        cut >>= 1;
    }
    if cut < 2 { None } else { Some(cut) }
}

/// Balanced serpentine seed order (C15): order(1) = [1]; order(2m) = flat_map(x in order(m):
/// [x, 2m + 1 - x]). Size 4 -> [1, 4, 2, 3] (1v4, 2v3); size 8 -> [1, 8, 4, 5, 2, 7, 3, 6]
/// (1v8, 4v5, 2v7, 3v6), which keeps #1 and #2 in opposite halves until the final.
pub fn seed_order(size: u32) -> Vec<u32> {
    assert!(
        size.is_power_of_two() && size >= 1,
        "seed_order requires a power of two",
    );
    let mut order = vec![1u32];
    while order.len() < size as usize {
        let m = order.len() as u32;
        order = order.iter().flat_map(|x| [*x, 2 * m + 1 - x]).collect();
    }
    order
}

/// Build a complete single-elimination tree for `bracket_by_seed` (index 0 = bracket seed 1,
/// length = present entrants <= field). Rounds are returned FINAL ROUND FIRST for insertion
/// ordering. Round-1 BYEs (a seed beyond the entrant list) are planned as BYE matches with
/// their winners pre-advanced into the round-2 slot they feed. When `active_first_round` is
/// set, the first round is the active one: playable matches get tables 1..k in match_index
/// order, skipping BYEs.
pub fn build_elimination_tree(
    bracket_by_seed: &[ParticipantId],
    field: u32,
    first_round_number: u32,
    stage: RoundStage,
    active_first_round: bool,
) -> Vec<RoundPlan> {
    debug_assert!(field.is_power_of_two() && field >= 2);
    let order = seed_order(field);
    let total_rounds = field.trailing_zeros() as u32; // log2(field)
    let present = bracket_by_seed.len();
    let seat_of = |seed: u32| -> Option<ParticipantId> {
        if (seed as usize) <= present {
            Some(bracket_by_seed[seed as usize - 1].clone())
        } else {
            None
        }
    };

    let mut rounds: Vec<Vec<MatchPlan>> = vec![Vec::new(); total_rounds as usize];
    for r in 1..=total_rounds {
        let count = field >> r;
        for i in 0..count {
            let next = if r < total_rounds {
                Some(NextMatchPlan {
                    round_number: first_round_number + r,
                    match_index: i / 2,
                    slot: (i % 2) as u8,
                })
            } else {
                None
            };
            let (seats, planned_bye) = if r == 1 {
                let s0 = order[(2 * i) as usize];
                let s1 = order[(2 * i + 1) as usize];
                match (seat_of(s0), seat_of(s1)) {
                    (Some(a), Some(b)) => (
                        vec![
                            SeatPlan { slot: 0, participant_id: a },
                            SeatPlan { slot: 1, participant_id: b },
                        ],
                        None,
                    ),
                    // Exactly one absent seed per pair: next_power_of_two guarantees
                    // n > field / 2. The BYE match has one seat and its winner fixed.
                    (Some(a), None) | (None, Some(a)) => (
                        vec![SeatPlan { slot: 0, participant_id: a.clone() }],
                        Some(PlannedBye { winner_id: a }),
                    ),
                    (None, None) => (Vec::new(), None),
                }
            } else {
                (Vec::new(), None)
            };
            rounds[(r - 1) as usize].push(MatchPlan {
                match_index: i,
                table_number: None,
                seats,
                next_match: next,
                planned_bye,
            });
        }
    }

    // Round-1 BYE winners advance into their round-2 slot immediately.
    if total_rounds >= 2 {
        let mut fills: Vec<(u32, u8, ParticipantId)> = Vec::new();
        for m in &rounds[0] {
            if let (Some(bye), Some(next)) = (&m.planned_bye, &m.next_match) {
                fills.push((next.match_index, next.slot, bye.winner_id.clone()));
            }
        }
        for (match_index, slot, winner) in fills {
            rounds[1][match_index as usize]
                .seats
                .push(SeatPlan { slot, participant_id: winner });
        }
        for m in rounds[1].iter_mut() {
            m.seats.sort_by_key(|s| s.slot);
        }
    }

    // Tables 1..k for the active first round, skipping BYE matches.
    if active_first_round {
        let mut table = 1u32;
        for m in rounds[0].iter_mut() {
            if m.planned_bye.is_none() && m.seats.len() == 2 {
                m.table_number = Some(table);
                table += 1;
            }
        }
    }

    rounds
        .into_iter()
        .enumerate()
        .map(|(idx, matches)| RoundPlan {
            round_number: first_round_number + idx as u32,
            stage,
            forced_rematch: false,
            matches,
        })
        .rev()
        .collect()
}

fn resolved_swiss_rounds(ctx: &EngineContext, config: &FormatConfig) -> u32 {
    if ctx.round_count > 0 {
        return ctx.round_count;
    }
    match config.swiss_rounds() {
        Some(r) => r,
        None => default_swiss_rounds(ctx.active_count().max(2)),
    }
}

fn played_pairs(ctx: &EngineContext) -> std::collections::BTreeSet<(ParticipantId, ParticipantId)> {
    ctx.rounds
        .iter()
        .flat_map(|r| r.matches.iter())
        .filter(|m| m.status == MatchStatus::Confirmed)
        .filter(|m| m.seats.len() == 2)
        .map(|m| EngineContext::pair_key(&m.seats[0].participant_id, &m.seats[1].participant_id))
        .collect()
}

/// Guards and verifies a confirmed outcome against the stored match record.
fn check_outcome<'a>(
    ctx: &'a EngineContext,
    outcome: &ConfirmedOutcome,
) -> Result<&'a MatchRecord, EngineError> {
    let record = ctx
        .find_match(&outcome.match_id)
        .ok_or_else(|| EngineError::UnknownMatch(outcome.match_id.clone()))?;
    match record.status {
        MatchStatus::Open | MatchStatus::PendingConfirm | MatchStatus::Disputed => {}
        MatchStatus::Scheduled => {
            return Err(EngineError::MatchNotResolvable(record.id.clone()));
        }
        MatchStatus::Confirmed | MatchStatus::Bye | MatchStatus::Voided => {
            return Err(EngineError::AlreadyResolved(record.id.clone()));
        }
    }
    if record.round_number != outcome.round_number
        || record.match_index != outcome.match_index
        || record.stage != outcome.stage
    {
        return Err(EngineError::InvalidOutcome(
            "confirmed outcome does not address the stored match".into(),
        ));
    }
    if !record.seats.iter().any(|s| s.participant_id == outcome.winner_id) {
        return Err(EngineError::WinnerNotSeated(
            outcome.winner_id.clone(),
            record.id.clone(),
        ));
    }
    if record.next_match_id != outcome.next_match_id || record.next_slot != outcome.next_slot {
        return Err(EngineError::InvalidOutcome(
            "confirmed outcome targets the wrong next match slot".into(),
        ));
    }
    Ok(record)
}

/// Elimination effect shared by the top cut and single elimination: the winner fills exactly
/// its next_match_id / next_slot; a round completes when every match is terminal; the final
/// round (all matches without a next link) completes the tournament.
fn elimination_effect(ctx: &EngineContext, outcome: &ConfirmedOutcome) -> Result<ResultEffect, EngineError> {
    let record = check_outcome(ctx, outcome)?;
    let mut effect = ResultEffect {
        advancement: None,
        round_complete: false,
        next_stage: None,
        tournament_complete: false,
    };
    if let (Some(to_match_id), Some(to_slot)) = (&record.next_match_id, record.next_slot) {
        effect.advancement = Some(Advancement {
            from_match_id: record.id.clone(),
            winner_id: outcome.winner_id.clone(),
            to_match_id: to_match_id.clone(),
            to_slot,
        });
    }
    let round = ctx
        .find_round(outcome.round_number)
        .ok_or_else(|| EngineError::InvalidOutcome(format!("round {} missing", outcome.round_number)))?;
    effect.round_complete = round
        .matches
        .iter()
        .all(|m| m.id == outcome.match_id || m.status.is_terminal());
    if effect.round_complete && round.matches.iter().all(|m| m.next_match_id.is_none()) {
        effect.tournament_complete = true;
    }
    Ok(effect)
}

// ---------------------------------------------------------------------------
// Swiss + optional Top Cut engine
// ---------------------------------------------------------------------------

/// Swiss / rotational rounds with an optional single-elimination top cut (C5 auto-clamp).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwissTopCutEngine;

impl SwissTopCutEngine {
    /// C-locked BYE rule: the lowest-ranked eligible entrant without a prior BYE; when every
    /// candidate already had one, the lowest-ranked candidate. `ranked_best_first` is in rank
    /// order (best first), so the winner is the last fit reading backwards.
    pub fn select_bye(
        ranked_best_first: &[ParticipantId],
        had_bye: &std::collections::BTreeSet<ParticipantId>,
    ) -> ParticipantId {
        ranked_best_first
            .iter()
            .rev()
            .find(|p| !had_bye.contains(*p))
            .or_else(|| ranked_best_first.last())
            .cloned()
            .expect("BYE selection needs a non-empty candidate list")
    }
}

/// Perfect matching over the ranked list avoiding rematches, trying candidates in rank order
/// and memoizing failed states. Deterministic: the first perfect matching in this order wins.
fn perfect_matching(
    list: &[ParticipantId],
    played: &std::collections::BTreeSet<(ParticipantId, ParticipantId)>,
) -> Option<Vec<(ParticipantId, ParticipantId)>> {
    fn dfs(
        list: &[ParticipantId],
        played: &std::collections::BTreeSet<(ParticipantId, ParticipantId)>,
        matched: &mut Vec<bool>,
        failed: &mut std::collections::HashSet<Vec<bool>>,
        out: &mut Vec<(usize, usize)>,
    ) -> bool {
        let Some(i) = (0..list.len()).find(|&i| !matched[i]) else {
            return true; // everyone paired
        };
        if !failed.insert(matched.clone()) {
            return false; // this remaining set already has no rematch-free pairing
        }
        for j in (i + 1)..list.len() {
            if matched[j] {
                continue;
            }
            if played.contains(&EngineContext::pair_key(&list[i], &list[j])) {
                continue; // rematch
            }
            matched[i] = true;
            matched[j] = true;
            out.push((i, j));
            if dfs(list, played, matched, failed, out) {
                return true;
            }
            out.pop();
            matched[i] = false;
            matched[j] = false;
        }
        false
    }

    let mut matched = vec![false; list.len()];
    let mut failed = std::collections::HashSet::new();
    let mut out: Vec<(usize, usize)> = Vec::new();
    if dfs(list, played, &mut matched, &mut failed, &mut out) {
        Some(
            out.iter()
                .map(|(i, j)| (list[*i].clone(), list[*j].clone()))
                .collect(),
        )
    } else {
        None
    }
}

/// Forced-rematch fallback: pair adjacent ranks so pairing stays total (audit
/// ROUND_FORCED_REMATCH covers the deviation).
fn any_matching(list: &[ParticipantId]) -> Vec<(ParticipantId, ParticipantId)> {
    list.chunks(2)
        .filter_map(|c| {
            if c.len() == 2 {
                Some((c[0].clone(), c[1].clone()))
            } else {
                None
            }
        })
        .collect()
}

/// Rank the entrants eligible for `round_number` by the locked tiebreaker chain.
fn ranked_eligible(ctx: &EngineContext, round_number: u32) -> Vec<ParticipantId> {
    let eligible: std::collections::BTreeSet<ParticipantId> = ctx
        .eligible(round_number)
        .iter()
        .map(|e| e.participant_id.clone())
        .collect();
    swiss_standings(ctx)
        .into_iter()
        .filter(|s| eligible.contains(&s.participant_id))
        .map(|s| s.participant_id)
        .collect()
}

fn plan_swiss_round(
    ctx: &EngineContext,
    round_number: u32,
    first_round: bool,
) -> Result<RoundPlan, EngineError> {
    let ranked = ranked_eligible(ctx, round_number);
    if ranked.len() < 2 {
        return Err(EngineError::InsufficientParticipants { minimum: 2, actual: ranked.len() });
    }
    let had_bye = ctx.participants_with_bye();
    let mut list = ranked.clone();
    let mut bye_holder: Option<ParticipantId> = None;
    if list.len() % 2 == 1 {
        let holder = SwissTopCutEngine::select_bye(&list, &had_bye);
        list.retain(|p| *p != holder);
        bye_holder = Some(holder);
    }

    let played = played_pairs(ctx);
    let (pairs, forced) = if first_round {
        // Round 1 locks the shape: seed order, top half vs bottom half, L[i] vs L[i + m/2].
        let m = list.len();
        let split: Vec<(ParticipantId, ParticipantId)> = (0..m / 2)
            .map(|i| (list[i].clone(), list[i + m / 2].clone()))
            .collect();
        (split, false)
    } else {
        match perfect_matching(&list, &played) {
            Some(pairs) => (pairs, false),
            None => (any_matching(&list), true),
        }
    };

    let mut matches: Vec<MatchPlan> = Vec::new();
    // Playable boards first so match_index i carries table i+1; the BYE match closes the round.
    for (a, b) in pairs {
        matches.push(MatchPlan {
            match_index: matches.len() as u32,
            table_number: None,
            seats: vec![
                SeatPlan { slot: 0, participant_id: a },
                SeatPlan { slot: 1, participant_id: b },
            ],
            next_match: None,
            planned_bye: None,
        });
    }
    if let Some(holder) = bye_holder {
        matches.push(MatchPlan {
            match_index: matches.len() as u32,
            table_number: None,
            seats: vec![SeatPlan { slot: 0, participant_id: holder.clone() }],
            next_match: None,
            planned_bye: Some(PlannedBye { winner_id: holder }),
        });
    }
    // Tables 1..k in pairing order (top board first); the BYE match has no table.
    let mut table = 1u32;
    for m in matches.iter_mut() {
        if m.planned_bye.is_none() {
            m.table_number = Some(table);
            table += 1;
        }
    }
    Ok(RoundPlan {
        round_number,
        stage: RoundStage::Swiss,
        forced_rematch: forced,
        matches,
    })
}

fn plan_top_cut(
    ctx: &EngineContext,
    config: &FormatConfig,
    next_round_number: u32,
) -> Result<Option<Vec<RoundPlan>>, EngineError> {
    let Some(configured) = config.top_cut() else {
        return Ok(None);
    };
    let Some(effective) = effective_top_cut(configured, ctx.active_count()) else {
        return Ok(None);
    };
    let swiss_total = resolved_swiss_rounds(ctx, config);
    // Candidates: ACTIVE entrants who were eligible for at least one Swiss round; bracket
    // seeds are their final Swiss ranks (DROPPED entrants stay ranked but are excluded).
    let candidates: std::collections::BTreeSet<ParticipantId> = ctx
        .entrants
        .iter()
        .filter(|e| e.status == ParticipantStatus::Active && e.entry_round <= swiss_total)
        .map(|e| e.participant_id.clone())
        .collect();
    let bracket: Vec<ParticipantId> = swiss_standings(ctx)
        .into_iter()
        .filter(|s| candidates.contains(&s.participant_id))
        .map(|s| s.participant_id)
        .take(effective as usize)
        .collect();
    if bracket.len() < 2 {
        return Ok(None);
    }
    // Re-clamp when drops shrank the candidate pool below the first clamp.
    let Some(effective) = effective_top_cut(effective, bracket.len()) else {
        return Ok(None);
    };
    let bracket = &bracket[..effective as usize];
    Ok(Some(build_elimination_tree(
        bracket,
        effective,
        next_round_number,
        RoundStage::TopCut,
        true,
    )))
}

impl PairingEngine for SwissTopCutEngine {
    fn format(&self) -> Format {
        Format::SwissTopCut
    }

    fn validate_config(
        &self,
        config: &FormatConfig,
        entrant_count: Option<usize>,
    ) -> Result<(), EngineError> {
        match config {
            FormatConfig::SwissTopCut { swiss_rounds, top_cut_size } => {
                if let Some(r) = swiss_rounds {
                    if !(1..=16).contains(r) {
                        return Err(EngineError::InvalidConfig(format!(
                            "swiss_rounds must be 1..=16, got {r}"
                        )));
                    }
                }
                if let Some(t) = top_cut_size {
                    if !(0..=8).contains(t) || (*t != 0 && !t.is_power_of_two()) {
                        return Err(EngineError::InvalidConfig(format!(
                            "top_cut_size must be 0, 2, 4 or 8, got {t}"
                        )));
                    }
                }
            }
            FormatConfig::SingleElimination => {
                return Err(EngineError::InvalidConfig(
                    "SwissTopCutEngine requires the SwissTopCut config".into(),
                ));
            }
        }
        if let Some(n) = entrant_count {
            if n < 2 {
                return Err(EngineError::InsufficientParticipants { minimum: 2, actual: n });
            }
        }
        Ok(())
    }

    fn resolve(
        &self,
        config: &FormatConfig,
        entrant_count: usize,
    ) -> Result<ResolvedFormat, EngineError> {
        self.validate_config(config, Some(entrant_count))?;
        match config {
            FormatConfig::SwissTopCut { swiss_rounds, top_cut_size } => {
                let round_count = match swiss_rounds {
                    Some(r) => *r,
                    None => default_swiss_rounds(entrant_count.max(2)),
                };
                Ok(ResolvedFormat {
                    round_count,
                    top_cut_size: top_cut_size.filter(|t| *t >= 2),
                    field_size: None,
                })
            }
            FormatConfig::SingleElimination => Err(EngineError::InvalidConfig(
                "SwissTopCutEngine requires the SwissTopCut config".into(),
            )),
        }
    }

    fn plan_initial(
        &self,
        ctx: &EngineContext,
        _config: &FormatConfig,
    ) -> Result<Vec<RoundPlan>, EngineError> {
        Ok(vec![plan_swiss_round(ctx, 1, true)?])
    }

    fn plan_next(
        &self,
        ctx: &EngineContext,
        config: &FormatConfig,
    ) -> Result<Option<Vec<RoundPlan>>, EngineError> {
        let Some(last) = ctx.rounds.last() else {
            return Ok(None); // the store uses plan_initial before any round exists
        };
        if !last.matches.iter().all(|m| m.status.is_terminal()) {
            return Err(EngineError::InvalidOutcome(
                "plan_next requires the previous round to be complete".into(),
            ));
        }
        if last.stage != RoundStage::Swiss {
            return Ok(None); // elimination / top-cut trees are pre-wired; nothing to generate
        }
        // Fewer than two ACTIVE participants auto-completes (C5).
        if ctx.active_count() < 2 {
            return Ok(None);
        }
        let swiss_total = resolved_swiss_rounds(ctx, config);
        if last.number < swiss_total {
            let eligible = ctx.eligible(last.number + 1).len();
            if eligible < 2 {
                return Ok(None); // nobody left to pair: auto-complete
            }
            return Ok(Some(vec![plan_swiss_round(ctx, last.number + 1, false)?]));
        }
        plan_top_cut(ctx, config, last.number + 1)
    }

    fn validate_result(
        &self,
        ctx: &EngineContext,
        config: &FormatConfig,
        outcome: &ConfirmedOutcome,
    ) -> Result<ResultEffect, EngineError> {
        let record = ctx
            .find_match(&outcome.match_id)
            .ok_or_else(|| EngineError::UnknownMatch(outcome.match_id.clone()))?;
        if record.stage != RoundStage::Swiss {
            return elimination_effect(ctx, outcome);
        }
        check_outcome(ctx, outcome)?;
        let mut effect = ResultEffect {
            advancement: None,
            round_complete: false,
            next_stage: None,
            tournament_complete: false,
        };
        let round = ctx
            .find_round(outcome.round_number)
            .ok_or_else(|| EngineError::InvalidOutcome(format!("round {} missing", outcome.round_number)))?;
        effect.round_complete = round
            .matches
            .iter()
            .all(|m| m.id == outcome.match_id || m.status.is_terminal());
        if effect.round_complete {
            let swiss_total = resolved_swiss_rounds(ctx, config);
            if outcome.round_number >= swiss_total {
                match config.top_cut() {
                    Some(_) if ctx.active_count() >= 2 => {
                        effect.next_stage = Some(RoundStage::TopCut);
                    }
                    _ => {
                        // No top cut, or fewer than two ACTIVE entrants: auto-complete (C5).
                        effect.tournament_complete = true;
                    }
                }
            }
        }
        Ok(effect)
    }

    fn standings(&self, ctx: &EngineContext, _config: &FormatConfig) -> Vec<Standing> {
        // All confirmed matches in all stages contribute (Swiss + top cut); DROPPED entrants
        // keep a frozen record and stay ranked.
        swiss_standings(ctx)
    }

    fn is_complete(&self, ctx: &EngineContext, config: &FormatConfig) -> bool {
        let Some(last) = ctx.rounds.last() else {
            return false;
        };
        if ctx.active_count() < 2 {
            return true; // auto-completed (C5)
        }
        if !last.matches.iter().all(|m| m.status.is_terminal()) {
            return false;
        }
        let swiss_total = resolved_swiss_rounds(ctx, config);
        match last.stage {
            RoundStage::Swiss => {
                if last.number < swiss_total {
                    false
                } else if config.top_cut().is_some() {
                    // Complete only once the top-cut tree exists and its final is terminal.
                    ctx.rounds
                        .iter()
                        .rev()
                        .find(|r| r.stage == RoundStage::TopCut)
                        .map(|r| r.matches.iter().all(|m| m.status.is_terminal()))
                        .unwrap_or(false)
                } else {
                    true
                }
            }
            RoundStage::TopCut | RoundStage::Elimination => true,
        }
    }

    fn champion(&self, ctx: &EngineContext, config: &FormatConfig) -> Option<ParticipantId> {
        // Top-cut final winner when a top cut exists, else the Swiss leader.
        if let Some(final_round) = ctx
            .rounds
            .iter()
            .rev()
            .find(|r| r.stage == RoundStage::TopCut)
        {
            if let Some(m) = final_round.matches.iter().find(|m| m.next_match_id.is_none()) {
                if m.status.is_resolved() {
                    return m.winner_id.clone();
                }
            }
            return None;
        }
        if self.is_complete(ctx, config) {
            swiss_standings(ctx).into_iter().next().map(|s| s.participant_id)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Classic Single Elimination engine
// ---------------------------------------------------------------------------

/// Power-of-two balanced bracket with top-seed round-1 BYEs (C15).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SingleEliminationEngine;

impl PairingEngine for SingleEliminationEngine {
    fn format(&self) -> Format {
        Format::SingleElimination
    }

    fn validate_config(
        &self,
        config: &FormatConfig,
        entrant_count: Option<usize>,
    ) -> Result<(), EngineError> {
        if *config != FormatConfig::SingleElimination {
            return Err(EngineError::InvalidConfig(
                "SingleEliminationEngine requires the SingleElimination config".into(),
            ));
        }
        if let Some(n) = entrant_count {
            if !(2..=256).contains(&n) {
                return Err(EngineError::InsufficientParticipants { minimum: 2, actual: n });
            }
        }
        Ok(())
    }

    fn resolve(
        &self,
        config: &FormatConfig,
        entrant_count: usize,
    ) -> Result<ResolvedFormat, EngineError> {
        self.validate_config(config, Some(entrant_count))?;
        let field = next_power_of_two(entrant_count as u32);
        Ok(ResolvedFormat {
            round_count: field.trailing_zeros() as u32,
            top_cut_size: None,
            field_size: Some(field),
        })
    }

    /// Builds the whole tree up front, final round first for insertion ordering. Round 1 is
    /// the active round (tables 1..k, BYE matches skipped); later rounds stay future/scheduled
    /// and table-less until the store activates them. BYE winners already occupy their
    /// round-2 seat.
    fn plan_initial(
        &self,
        ctx: &EngineContext,
        _config: &FormatConfig,
    ) -> Result<Vec<RoundPlan>, EngineError> {
        let mut entrants = ctx.eligible(1);
        entrants.sort_by_key(|e| e.seed);
        let n = entrants.len();
        if n < 2 {
            return Err(EngineError::InsufficientParticipants { minimum: 2, actual: n });
        }
        let field = next_power_of_two(n as u32);
        let bracket: Vec<ParticipantId> =
            entrants.iter().map(|e| e.participant_id.clone()).collect();
        Ok(build_elimination_tree(
            &bracket,
            field,
            1,
            RoundStage::Elimination,
            true,
        ))
    }

    fn plan_next(
        &self,
        _ctx: &EngineContext,
        _config: &FormatConfig,
    ) -> Result<Option<Vec<RoundPlan>>, EngineError> {
        // The whole tree exists from the start; the store only activates the next round.
        Ok(None)
    }

    fn validate_result(
        &self,
        ctx: &EngineContext,
        _config: &FormatConfig,
        outcome: &ConfirmedOutcome,
    ) -> Result<ResultEffect, EngineError> {
        elimination_effect(ctx, outcome)
    }

    /// Placement standings: champion 1, final loser 2, losers of tree round r share
    /// 1 + field_size / 2^r; still-alive players carry their current round's provisional
    /// placement. Sorted rank asc then seed asc.
    fn standings(&self, ctx: &EngineContext, _config: &FormatConfig) -> Vec<Standing> {
        elimination_placement_standings(ctx)
    }

    fn is_complete(&self, ctx: &EngineContext, _config: &FormatConfig) -> bool {
        !ctx.rounds.is_empty()
            && ctx
                .rounds
                .iter()
                .all(|r| r.matches.iter().all(|m| m.status.is_terminal()))
    }

    fn champion(&self, ctx: &EngineContext, _config: &FormatConfig) -> Option<ParticipantId> {
        let final_round = ctx.rounds.iter().max_by_key(|r| r.number)?;
        let m = final_round.matches.iter().find(|m| m.next_match_id.is_none())?;
        if m.status.is_resolved() {
            m.winner_id.clone()
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Tests (the Unified Test Registry hb-core engine names)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Entrant, RoundId, RoundRecord, RoundStatus, TournamentId, TournamentStatus};

    fn pid(seed: u32) -> ParticipantId {
        ParticipantId::new(format!("p{seed}"))
    }

    fn ctx_with_seeds(n: u32) -> EngineContext {
        EngineContext {
            tournament_id: TournamentId::new("01900000-0000-7000-8000-000000000001".to_string()),
            seed: 42,
            status: TournamentStatus::InProgress,
            round_count: 0,
            top_cut_size: None,
            current_round: 0,
            entrants: (1..=n)
                .map(|s| Entrant {
                    participant_id: pid(s),
                    seed: s,
                    status: ParticipantStatus::Active,
                    entry_round: 1,
                    has_bye: false,
                })
                .collect(),
            rounds: Vec::new(),
        }
    }

    fn swiss_cfg(swiss_rounds: Option<u32>, top_cut: Option<u32>) -> FormatConfig {
        FormatConfig::SwissTopCut { swiss_rounds, top_cut_size: top_cut }
    }

    /// Applies planned rounds the way hb-store does: first planned round ACTIVE with playable
    /// matches OPEN, later rounds SCHEDULED, planned BYEs confirmed with their winner set.
    fn apply_plans(ctx: &mut EngineContext, plans: &[RoundPlan]) {
        let first = plans.iter().map(|p| p.round_number).min().expect("plans non-empty");
        let mut ids: std::collections::BTreeMap<(u32, u32), MatchId> = Default::default();
        for plan in plans {
            for m in &plan.matches {
                ids.insert(
                    (plan.round_number, m.match_index),
                    MatchId::new(format!("r{}m{}", plan.round_number, m.match_index)),
                );
            }
        }
        for plan in plans {
            let active = plan.round_number == first;
            let matches = plan
                .matches
                .iter()
                .map(|m| MatchRecord {
                    id: ids[&(plan.round_number, m.match_index)].clone(),
                    round_number: plan.round_number,
                    stage: plan.stage,
                    match_index: m.match_index,
                    status: if m.planned_bye.is_some() {
                        MatchStatus::Bye
                    } else if active {
                        MatchStatus::Open
                    } else {
                        MatchStatus::Scheduled
                    },
                    seats: m.seats.clone(),
                    winner_id: m.planned_bye.as_ref().map(|b| b.winner_id.clone()),
                    next_match_id: m
                        .next_match
                        .as_ref()
                        .map(|n| ids[&(n.round_number, n.match_index)].clone()),
                    next_slot: m.next_match.as_ref().map(|n| n.slot),
                })
                .collect();
            ctx.rounds.push(RoundRecord {
                id: RoundId::new(format!("round{}", plan.round_number)),
                number: plan.round_number,
                stage: plan.stage,
                status: if active { RoundStatus::Active } else { RoundStatus::Scheduled },
                matches,
            });
        }
        ctx.rounds.sort_by_key(|r| r.number);
        ctx.current_round = ctx.rounds.last().map(|r| r.number).unwrap_or(0);
    }

    /// Confirms one open match (slot 0 wins - deterministic), applies the store-side effects
    /// (status, winner, advancement seat, round completion) and returns the engine effect.
    fn confirm_match(
        engine: &dyn PairingEngine,
        ctx: &mut EngineContext,
        config: &FormatConfig,
        match_id: &MatchId,
    ) -> ResultEffect {
        let outcome = {
            let m = ctx.find_match(match_id).expect("match exists");
            ConfirmedOutcome {
                match_id: m.id.clone(),
                round_number: m.round_number,
                stage: m.stage,
                match_index: m.match_index,
                seats: m.seats.clone(),
                winner_id: m.seats[0].participant_id.clone(),
                source: ResolvedBy::DualConfirm,
                next_match_id: m.next_match_id.clone(),
                next_slot: m.next_slot,
            }
        };
        let effect = engine.validate_result(ctx, config, &outcome).expect("valid result");
        let round_number = outcome.round_number;
        {
            let m = ctx
                .find_match_mut(match_id)
                .expect("match exists");
            m.status = MatchStatus::Confirmed;
            m.winner_id = Some(outcome.winner_id.clone());
        }
        if let Some(adv) = &effect.advancement {
            let target = ctx
                .rounds
                .iter_mut()
                .flat_map(|r| r.matches.iter_mut())
                .find(|m| &m.id == &adv.to_match_id)
                .expect("advancement target exists");
            target.seats.push(SeatPlan {
                slot: adv.to_slot,
                participant_id: adv.winner_id.clone(),
            });
            target.seats.sort_by_key(|s| s.slot);
        }
        if effect.round_complete {
            if let Some(r) = ctx.find_round_mut(round_number) {
                r.status = RoundStatus::Completed;
            }
        }
        effect
    }

    /// Drives a full event exactly like the store flow: confirm every match of the ACTIVE
    /// round, then generate the next round / top cut or activate the next scheduled round.
    /// Returns a JSON transcript (plans, rounds, standings, champion) for byte comparison.
    fn simulate_swiss_event(n: u32, swiss_rounds: Option<u32>, top_cut: Option<u32>) -> String {
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(swiss_rounds, top_cut);
        let mut ctx = ctx_with_seeds(n);
        let mut transcript: Vec<RoundPlan> = Vec::new();
        let plans = engine.plan_initial(&ctx, &cfg).expect("initial plan");
        transcript.extend(plans.iter().cloned());
        apply_plans(&mut ctx, &plans);
        let mut complete = engine.is_complete(&ctx, &cfg);
        for _ in 0..64 {
            if complete {
                break;
            }
            let active_number = match ctx
                .rounds
                .iter()
                .find(|r| r.status == RoundStatus::Active)
            {
                Some(r) => r.number,
                None => break,
            };
            let open: Vec<MatchId> = ctx
                .find_round(active_number)
                .expect("active round")
                .matches
                .iter()
                .filter(|m| m.status == MatchStatus::Open)
                .map(|m| m.id.clone())
                .collect();
            let mut generated_tree = false;
            for mid in &open {
                let effect = confirm_match(&engine, &mut ctx, &cfg, mid);
                if effect.next_stage == Some(RoundStage::TopCut) {
                    let tree = engine
                        .plan_next(&ctx, &cfg)
                        .expect("top cut plan");
                    match tree {
                        Some(tree) => {
                            transcript.extend(tree.iter().cloned());
                            apply_plans(&mut ctx, &tree);
                            generated_tree = true;
                        }
                        None => complete = true,
                    }
                }
                if effect.tournament_complete {
                    complete = true;
                }
            }
            if complete || generated_tree {
                continue;
            }
            // Key off the highest COMPLETED round: pre-wired tree rounds may sit behind it as
            // SCHEDULED and need activation, Swiss rounds need plan_next.
            let completed_rounds: Vec<(u32, RoundStage)> = ctx
                .rounds
                .iter()
                .filter(|r| r.status == RoundStatus::Completed)
                .map(|r| (r.number, r.stage))
                .collect();
            let Some((_, stage)) = completed_rounds.last().copied() else {
                break;
            };
            if stage == RoundStage::Swiss {
                match engine.plan_next(&ctx, &cfg).expect("next swiss plan") {
                    Some(next) => {
                        transcript.extend(next.iter().cloned());
                        apply_plans(&mut ctx, &next);
                    }
                    None => complete = true,
                }
            } else {
                // Elimination: activate the next scheduled round and open its full matches.
                if let Some(next) = ctx
                    .rounds
                    .iter_mut()
                    .find(|r| r.status == RoundStatus::Scheduled)
                {
                    next.status = RoundStatus::Active;
                    for m in next.matches.iter_mut() {
                        if m.status == MatchStatus::Scheduled && m.seats.len() == 2 {
                            m.status = MatchStatus::Open;
                        }
                    }
                    ctx.current_round = next.number;
                } else {
                    complete = true;
                }
            }
        }
        let standings = engine.standings(&ctx, &cfg);
        let champion = engine.champion(&ctx, &cfg);
        let done = engine.is_complete(&ctx, &cfg);
        serde_json::json!({
            "plans": transcript,
            "rounds": ctx.rounds,
            "standings": standings,
            "champion": champion,
            "complete": done,
        })
        .to_string()
    }

    fn seats_of(plan: &MatchPlan) -> Vec<u32> {
        plan.seats
            .iter()
            .map(|s| s.participant_id.as_str().trim_start_matches('p').parse().unwrap())
            .collect()
    }

    #[test]
    fn default_swiss_rounds_follow_the_locked_table() {
        assert_eq!(default_swiss_rounds(1), 1);
        assert_eq!(default_swiss_rounds(2), 1);
        assert_eq!(default_swiss_rounds(4), 2);
        assert_eq!(default_swiss_rounds(5), 3);
        assert_eq!(default_swiss_rounds(8), 3);
        assert_eq!(default_swiss_rounds(9), 4);
        assert_eq!(default_swiss_rounds(16), 4);
        assert_eq!(default_swiss_rounds(17), 5);
        assert_eq!(default_swiss_rounds(256), 8);
    }

    #[test]
    fn seed_order_is_the_balanced_serpentine() {
        assert_eq!(seed_order(1), vec![1]);
        assert_eq!(seed_order(2), vec![1, 2]);
        assert_eq!(seed_order(4), vec![1, 4, 2, 3]);
        assert_eq!(seed_order(8), vec![1, 8, 4, 5, 2, 7, 3, 6]);
        let o16 = seed_order(16);
        assert_eq!(o16[0], 1);
        assert_eq!(o16[1], 16); // #1 and #2... #16 opens the mirror half
        assert_eq!(&o16[14..16], &[6, 11]);
        // #1 and #2 sit in opposite halves until the final.
        let o8 = seed_order(8);
        assert!(o8.iter().position(|s| *s == 1).unwrap() < 4);
        assert!(o8.iter().position(|s| *s == 2).unwrap() >= 4);
    }

    #[test]
    fn effective_top_cut_clamps_to_power_of_two() {
        assert_eq!(effective_top_cut(8, 6), Some(4));
        assert_eq!(effective_top_cut(8, 3), Some(2));
        assert_eq!(effective_top_cut(8, 2), Some(2));
        assert_eq!(effective_top_cut(4, 9), Some(4));
        assert_eq!(effective_top_cut(2, 256), Some(2));
        assert_eq!(effective_top_cut(8, 1), None);
        assert_eq!(effective_top_cut(0, 8), None);
    }

    #[test]
    fn swiss_first_round_pairs_top_half_vs_bottom_half() {
        // Round 1: seed order, L[i] vs L[i + m/2]; odd fields BYE the lowest-ranked entrant.
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(None, None);
        let ctx = ctx_with_seeds(5);
        let plans = engine.plan_initial(&ctx, &cfg).expect("round 1");
        assert_eq!(plans.len(), 1);
        let round = &plans[0];
        assert_eq!(round.round_number, 1);
        assert_eq!(round.stage, RoundStage::Swiss);
        assert!(!round.forced_rematch);
        // Seeds [1, 2, 3, 4] after the BYE: 1v3, 2v4.
        assert_eq!(seats_of(&round.matches[0]), vec![1, 3]);
        assert_eq!(seats_of(&round.matches[1]), vec![2, 4]);
        assert_eq!(round.matches[2].planned_bye.as_ref().map(|b| b.winner_id.as_str()), Some("p5"));
        assert_eq!(round.matches[0].table_number, Some(1));
        assert_eq!(round.matches[1].table_number, Some(2));
        assert_eq!(round.matches[2].table_number, None);
        // Four players: L = [1, 2, 3, 4] -> 1v3 and 2v4.
        let ctx4 = ctx_with_seeds(4);
        let round4 = &engine.plan_initial(&ctx4, &cfg).expect("round 1")[0];
        assert_eq!(seats_of(&round4.matches[0]), vec![1, 3]);
        assert_eq!(seats_of(&round4.matches[1]), vec![2, 4]);
    }

    #[test]
    fn bye_goes_to_lowest_ranked_without_bye() {
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(Some(2), None);
        let mut ctx = ctx_with_seeds(5);
        let plans = engine.plan_initial(&ctx, &cfg).expect("round 1");
        apply_plans(&mut ctx, &plans);
        // Round 1: 1v3, 2v4, BYE to seed 5. Confirm: 1, 2 and 5 all sit at one win.
        let open: Vec<MatchId> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &open {
            confirm_match(&engine, &mut ctx, &cfg, mid);
        }
        assert_eq!(ctx.find_round(1).unwrap().status, RoundStatus::Completed);
        let next = engine
            .plan_next(&ctx, &cfg)
            .expect("round 2")
            .expect("a second swiss round");
        let round2 = &next[0];
        assert_eq!(round2.round_number, 2);
        // Ranks after round 1: [p1, p2, p5, p3, p4]; the lowest-ranked without a prior BYE
        // is p4 (seed 3 and 4 both sit at zero; p4 is the lower rank).
        let bye = round2
            .matches
            .iter()
            .find(|m| m.planned_bye.is_some())
            .expect("odd field must have a BYE");
        assert_eq!(bye.planned_bye.as_ref().map(|b| b.winner_id.as_str()), Some("p4"));
        //
        // Direct select_bye sealing: lowest-ranked without a prior BYE, else the lowest overall.
        let ranked = vec![pid(1), pid(2), pid(3), pid(4)];
        let mut had = std::collections::BTreeSet::new();
        assert_eq!(SwissTopCutEngine::select_bye(&ranked, &had), pid(4));
        had.insert(pid(4));
        assert_eq!(SwissTopCutEngine::select_bye(&ranked, &had), pid(3));
        for p in &ranked {
            had.insert(p.clone());
        }
        assert_eq!(SwissTopCutEngine::select_bye(&ranked, &had), pid(4)); // everyone had one
    }

    #[test]
    fn swiss_pairs_avoid_rematches_when_possible() {
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(Some(2), None);
        let mut ctx = ctx_with_seeds(4);
        // Hand-built round 1: 1v2 and 3v4 both confirmed, so the naive rank-order pairing
        // (1v2, 3v4) would be a full rematch.
        let seats = |slot: u8, s: u32| SeatPlan { slot, participant_id: pid(s) };
        let mk = |index: u32, a: u32, b: u32, winner: u32| MatchRecord {
            id: MatchId::new(format!("r1m{index}")),
            round_number: 1,
            stage: RoundStage::Swiss,
            match_index: index,
            status: MatchStatus::Confirmed,
            seats: vec![seats(0, a), seats(1, b)],
            winner_id: Some(pid(winner)),
            next_match_id: None,
            next_slot: None,
        };
        ctx.rounds.push(RoundRecord {
            id: RoundId::new("round1".to_string()),
            number: 1,
            stage: RoundStage::Swiss,
            status: RoundStatus::Completed,
            matches: vec![mk(0, 1, 2, 1), mk(1, 3, 4, 3)],
        });
        ctx.current_round = 1;
        let next = engine
            .plan_next(&ctx, &cfg)
            .expect("round 2")
            .expect("a second swiss round");
        let round2 = &next[0];
        // Backtracking in rank order [p1, p2, p3, p4]: 1 skips 2 (rematch) and takes 3,
        // leaving 2v4 - no rematch anywhere.
        assert_eq!(seats_of(&round2.matches[0]), vec![1, 3]);
        assert_eq!(seats_of(&round2.matches[1]), vec![2, 4]);
        assert!(!round2.forced_rematch);
        //
        // When no rematch-free matching exists the engine stays total and flags the round:
        // two players who already met must be paired again with forced_rematch = true.
        let mut ctx2 = ctx_with_seeds(2);
        ctx2.rounds.push(RoundRecord {
            id: RoundId::new("round1".to_string()),
            number: 1,
            stage: RoundStage::Swiss,
            status: RoundStatus::Completed,
            matches: vec![mk(0, 1, 2, 1)],
        });
        ctx2.current_round = 1;
        let forced = engine
            .plan_next(&ctx2, &cfg)
            .expect("round 2")
            .expect("forced rematch round");
        assert!(forced[0].forced_rematch);
        assert_eq!(seats_of(&forced[0].matches[0]), vec![1, 2]);
    }

    #[test]
    fn swiss_round_deterministic_for_same_context() {
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(Some(3), Some(4));
        let mut ctx = ctx_with_seeds(8);
        let a = serde_json::to_string(&engine.plan_initial(&ctx, &cfg).unwrap()).unwrap();
        let b = serde_json::to_string(&engine.plan_initial(&ctx, &cfg).unwrap()).unwrap();
        assert_eq!(a, b, "same context must yield byte-identical plans");
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        let open: Vec<MatchId> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &open {
            confirm_match(&engine, &mut ctx, &cfg, mid);
        }
        let plan_a = serde_json::to_string(&engine.plan_next(&ctx, &cfg).unwrap().unwrap()).unwrap();
        let plan_b = serde_json::to_string(&engine.plan_next(&ctx, &cfg).unwrap().unwrap()).unwrap();
        assert_eq!(plan_a, plan_b, "plan_next must be deterministic for the same context");
        // And the persisted seed does not influence pairing: a different seed, same plans.
        let mut ctx_other_seed = ctx_with_seeds(8);
        ctx_other_seed.seed = 987_654_321;
        let other = serde_json::to_string(&engine.plan_initial(&ctx_other_seed, &cfg).unwrap()).unwrap();
        assert_eq!(a, other);
    }

    #[test]
    fn swiss_round_completion_generates_next_or_concludes() {
        let engine = SwissTopCutEngine;

        // Four players, two Swiss rounds, no top cut: completing round 1 generates round 2,
        // completing round 2 concludes the tournament.
        let cfg = swiss_cfg(Some(2), None);
        let mut ctx = ctx_with_seeds(4);
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        let r1: Vec<MatchId> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        let mut last_effect = None;
        for mid in &r1 {
            last_effect = Some(confirm_match(&engine, &mut ctx, &cfg, mid));
        }
        let effect = last_effect.take().unwrap();
        assert!(effect.round_complete);
        assert!(!effect.tournament_complete);
        assert_eq!(effect.next_stage, None);
        let next = engine.plan_next(&ctx, &cfg).unwrap().expect("round 2 exists");
        assert_eq!(next[0].round_number, 2);
        assert_eq!(next[0].stage, RoundStage::Swiss);
        apply_plans(&mut ctx, &next);
        let r2: Vec<MatchId> = ctx
            .find_round(2)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &r2 {
            last_effect = Some(confirm_match(&engine, &mut ctx, &cfg, mid));
        }
        let effect = last_effect.take().unwrap();
        assert!(effect.round_complete);
        assert!(effect.tournament_complete, "no top cut: final Swiss round concludes");
        assert!(engine.plan_next(&ctx, &cfg).unwrap().is_none());
        assert!(engine.is_complete(&ctx, &cfg));
        assert_eq!(engine.champion(&ctx, &cfg).as_ref().map(|p| p.as_str()), Some("p1"));

        // With a top cut, completing the final Swiss round yields next_stage = TOP_CUT and the
        // following plan_next returns the full clamped tree (round numbers continue).
        let cfg_cut = swiss_cfg(Some(1), Some(2));
        let mut ctx_cut = ctx_with_seeds(4);
        {
            let plans = engine.plan_initial(&ctx_cut, &cfg_cut).unwrap();
            apply_plans(&mut ctx_cut, &plans);
        }
        let r1: Vec<MatchId> = ctx_cut
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        let mut effect = None;
        for mid in &r1 {
            effect = Some(confirm_match(&engine, &mut ctx_cut, &cfg_cut, mid));
        }
        let effect = effect.unwrap();
        assert!(effect.round_complete);
        assert_eq!(effect.next_stage, Some(RoundStage::TopCut));
        assert!(!effect.tournament_complete);
        let tree = engine
            .plan_next(&ctx_cut, &cfg_cut)
            .unwrap()
            .expect("top cut tree");
        assert_eq!(tree.len(), 1); // clamp(2) -> one final
        assert_eq!(tree[0].round_number, 2); // numbering continues
        assert_eq!(tree[0].stage, RoundStage::TopCut);
        apply_plans(&mut ctx_cut, &tree);
        let final_id = ctx_cut
            .find_round(2)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .next()
            .expect("top cut final is open");
        let effect = confirm_match(&engine, &mut ctx_cut, &cfg_cut, &final_id);
        assert!(effect.tournament_complete);
        assert!(engine.is_complete(&ctx_cut, &cfg_cut));
        assert_eq!(
            engine.champion(&ctx_cut, &cfg_cut).as_ref().map(|p| p.as_str()),
            Some("p1"),
        );

        // Fewer than two ACTIVE entrants auto-completes instead of pairing (C5).
        let cfg = swiss_cfg(Some(2), None);
        let mut ctx_drop = ctx_with_seeds(4);
        {
            let plans = engine.plan_initial(&ctx_drop, &cfg).unwrap();
            apply_plans(&mut ctx_drop, &plans);
        }
        ctx_drop.entrants[3].status = ParticipantStatus::Dropped;
        ctx_drop.entrants[2].status = ParticipantStatus::Dropped;
        ctx_drop.entrants[1].status = ParticipantStatus::Dropped;
        let r1: Vec<MatchId> = ctx_drop
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &r1 {
            confirm_match(&engine, &mut ctx_drop, &cfg, mid);
        }
        assert!(engine.plan_next(&ctx_drop, &cfg).unwrap().is_none());
        assert!(engine.is_complete(&ctx_drop, &cfg));
    }

    #[test]
    fn top_cut_seeding_standard() {
        // C15: the top cut uses the balanced serpentine order on Swiss ranks -
        // top 4 -> 1v4, 2v3; top 8 -> 1v8, 4v5, 2v7, 3v6; #1 vs #2 only in the final.
        let engine = SwissTopCutEngine;

        // Eight players, one completed Swiss round with seeds 1..4 winning: ranks == seeds.
        let cfg = swiss_cfg(Some(1), Some(8));
        let mut ctx = ctx_with_seeds(8);
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        let r1: Vec<MatchId> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &r1 {
            confirm_match(&engine, &mut ctx, &cfg, mid);
        }
        let tree = engine
            .plan_next(&ctx, &cfg)
            .unwrap()
            .expect("top cut tree for 8 players");
        // Clamp(8, 8 active) -> 8: two rounds before the final, three rounds total.
        assert_eq!(tree.len(), 3); // final first: rounds 4, 3, 2
        let first_cut = &tree[2]; // round 2 overall (tree round 1)
        assert_eq!(first_cut.round_number, 2);
        assert_eq!(first_cut.stage, RoundStage::TopCut);
        let pairs: Vec<Vec<u32>> = first_cut.matches.iter().map(seats_of).collect();
        assert_eq!(
            pairs,
            vec![vec![1, 8], vec![4, 5], vec![2, 7], vec![3, 6]],
        );
        // Table numbers 1..4 for the active first top-cut round.
        assert_eq!(
            first_cut.matches.iter().map(|m| m.table_number).collect::<Vec<_>>(),
            vec![Some(1), Some(2), Some(3), Some(4)],
        );
        // Wiring: match i of the cut feeds match i/2 slot i%2; #1 (match 0) and #2 (match 2)
        // can only meet in the final (match 0 feeds semi 0 slot 0; match 2 feeds semi 1 slot 0).
        assert_eq!(
            first_cut.matches[0].next_match.as_ref().map(|n| (n.match_index, n.slot)),
            Some((0, 0)),
        );
        assert_eq!(
            first_cut.matches[2].next_match.as_ref().map(|n| (n.match_index, n.slot)),
            Some((1, 0)),
        );
        let final_plan = &tree[0];
        assert_eq!(final_plan.matches.len(), 1);
        assert_eq!(final_plan.matches[0].next_match, None);

        // Top cut of 4 -> 1v4, 2v3.
        let cfg4 = swiss_cfg(Some(1), Some(4));
        let mut ctx4 = ctx_with_seeds(8);
        {
            let plans = engine.plan_initial(&ctx4, &cfg4).unwrap();
            apply_plans(&mut ctx4, &plans);
        }
        let r1: Vec<MatchId> = ctx4
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        for mid in &r1 {
            confirm_match(&engine, &mut ctx4, &cfg4, mid);
        }
        let tree4 = engine
            .plan_next(&ctx4, &cfg4)
            .unwrap()
            .expect("top cut tree for cut of 4");
        assert_eq!(tree4.len(), 2); // final first
        let first_cut4 = &tree4[1];
        let pairs4: Vec<Vec<u32>> = first_cut4.matches.iter().map(seats_of).collect();
        assert_eq!(pairs4, vec![vec![1, 4], vec![2, 3]]);
    }

    #[test]
    fn top_cut_effective_size_handles_drops() {
        // C5: configured 8 with 6 active -> cut of 4; with 3 active -> cut of 2; drops keep the
        // dropped entrants ranked but out of the bracket.
        let engine = SwissTopCutEngine;
        let cfg = swiss_cfg(Some(1), Some(8));
        let mut ctx = ctx_with_seeds(8);
        // Drops 7 and 8 before start; they stay in the roster as DROPPED.
        ctx.entrants[6].status = ParticipantStatus::Dropped;
        ctx.entrants[7].status = ParticipantStatus::Dropped;
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        // Round 1 was planned for the six ACTIVE entrants (even, no BYE).
        let r1: Vec<MatchId> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Open)
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(r1.len(), 3);
        for mid in &r1 {
            confirm_match(&engine, &mut ctx, &cfg, mid);
        }
        let tree = engine
            .plan_next(&ctx, &cfg)
            .unwrap()
            .expect("top cut tree");
        // Effective cut = 4 (largest power of two <= min(8, 6 active)); the bracket seeds are
        // the Swiss ranks of ACTIVE entrants only.
        assert_eq!(tree.len(), 2); // cut of 4: final first (round 3, round 2)
        let first_cut = &tree[1];
        let bracket: Vec<&str> = first_cut
            .matches
            .iter()
            .flat_map(|m| m.seats.iter().map(|s| s.participant_id.as_str()))
            .collect();
        assert_eq!(bracket, vec!["p1", "p4", "p2", "p3"]); // 1v4, 2v3 over ranks
        assert_eq!(first_cut.round_number, 2);
        assert_eq!(tree[0].round_number, 3);

        // Three active entrants: clamp(8, 3) -> 2, a single final.
        let mut ctx3 = ctx_with_seeds(8);
        for e in ctx3.entrants.iter_mut().skip(3) {
            e.status = ParticipantStatus::Dropped;
        }
        assert_eq!(engine.resolve(&cfg, 3).unwrap().top_cut_size, Some(8));
        let effective = effective_top_cut(8, 3);
        assert_eq!(effective, Some(2));
        let _ = engine;
        let _ = ctx3;
    }

    #[test]
    fn single_elim_seeds_1_vs_n_and_byes_top_seeds() {
        // C15: seed_order(8) = [1, 8, 4, 5, 2, 7, 3, 6]; six entrants -> field 8 with two
        // round-1 BYEs awarded to the top seeds (1 and 2), each in a distinct first-round match.
        let engine = SingleEliminationEngine;
        let cfg = FormatConfig::SingleElimination;
        let ctx = ctx_with_seeds(6);
        let resolved = engine.resolve(&cfg, 6).unwrap();
        assert_eq!(resolved.field_size, Some(8));
        assert_eq!(resolved.round_count, 3);
        let plans = engine.plan_initial(&ctx, &cfg).unwrap();
        // Final round first for store insertion ordering: rounds 3, 2, 1.
        assert_eq!(plans.iter().map(|r| r.round_number).collect::<Vec<_>>(), vec![3, 2, 1]);
        assert_eq!(plans.iter().map(|r| r.stage).collect::<Vec<_>>(), vec![
            RoundStage::Elimination,
            RoundStage::Elimination,
            RoundStage::Elimination,
        ]);
        let round1 = &plans[2];
        let pairs: Vec<Vec<u32>> = round1.matches.iter().map(seats_of).collect();
        assert_eq!(
            pairs,
            vec![vec![1], vec![4, 5], vec![2], vec![3, 6]],
        );
        // BYE matches: one seat each, winners are the top two seeds.
        let byes: Vec<&MatchPlan> =
            round1.matches.iter().filter(|m| m.planned_bye.is_some()).collect();
        assert_eq!(byes.len(), 2);
        assert_eq!(byes[0].planned_bye.as_ref().map(|b| b.winner_id.as_str()), Some("p1"));
        assert_eq!(byes[1].planned_bye.as_ref().map(|b| b.winner_id.as_str()), Some("p2"));
        assert_eq!(byes[0].table_number, None);
        assert_eq!(round1.matches[1].table_number, Some(1)); // playable matches get tables
        assert_eq!(round1.matches[3].table_number, Some(2));
        // Tree wiring: round r match i feeds round r+1 match i/2 slot i%2.
        assert_eq!(
            round1.matches[1].next_match.as_ref().map(|n| (n.round_number, n.match_index, n.slot)),
            Some((2, 0, 1)),
        );
        assert_eq!(
            round1.matches[3].next_match.as_ref().map(|n| (n.round_number, n.match_index, n.slot)),
            Some((2, 1, 1)),
        );
        // BYE winners already sit in their round-2 slots (auto-advance at creation).
        let round2 = &plans[1];
        assert_eq!(seats_of(&round2.matches[0]), vec![1]); // p1 via match 0 slot 0
        assert_eq!(seats_of(&round2.matches[1]), vec![2]); // p2 via match 2 slot 0
        assert_eq!(round2.matches[0].next_match.as_ref().map(|n| (n.round_number, n.match_index, n.slot)),
            Some((3, 0, 0)));
        // The final round is wired to nothing.
        assert_eq!(plans[0].matches[0].next_match, None);
    }

    #[test]
    fn winner_advances_to_next_match_slot() {
        let engine = SingleEliminationEngine;
        let cfg = FormatConfig::SingleElimination;
        let mut ctx = ctx_with_seeds(4);
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        // Field 4: [1, 4, 2, 3] -> match 0 = 1v4, match 1 = 2v3, round 2 is the final.
        let round1 = ctx.find_round(1).unwrap();
        assert_eq!(round1.matches.len(), 2);
        let m0 = round1.matches[0].id.clone();
        let m1 = round1.matches[1].id.clone();
        let final_id = ctx.find_round(2).unwrap().matches[0].id.clone();

        // A winner outside the seats is refused; a wrong next_slot is refused.
        let mut hostile = confirm_result_of(&ctx, &m0);
        hostile.winner_id = ParticipantId::new("p99".to_string());
        assert!(matches!(
            engine.validate_result(&ctx, &cfg, &hostile),
            Err(EngineError::WinnerNotSeated(_, _)),
        ));
        let mut wrong_slot = confirm_result_of(&ctx, &m0);
        wrong_slot.next_slot = Some(1);
        assert!(matches!(
            engine.validate_result(&ctx, &cfg, &wrong_slot),
            Err(EngineError::InvalidOutcome(_)),
        ));

        let effect = confirm_match(&engine, &mut ctx, &cfg, &m0);
        let adv = effect.advancement.expect("winner must advance");
        assert_eq!(adv.from_match_id, m0);
        assert_eq!(adv.to_match_id, final_id);
        assert_eq!(adv.to_slot, 0);
        assert_eq!(
            ctx.find_round(2).unwrap().matches[0].seats.clone(),
            vec![SeatPlan { slot: 0, participant_id: pid(1) }],
        );

        let effect = confirm_match(&engine, &mut ctx, &cfg, &m1);
        let adv = effect.advancement.expect("winner must advance");
        assert_eq!(adv.to_slot, 1);
        assert!(!effect.tournament_complete);
        assert_eq!(ctx.find_round(2).unwrap().matches[0].seats.len(), 2);

        // A resolved match refuses a second resolution.
        let replay = confirm_result_of(&ctx, &m0);
        assert_eq!(
            engine.validate_result(&ctx, &cfg, &replay),
            Err(EngineError::AlreadyResolved(m0.clone())),
        );

        // Activating the final and confirming it completes the tournament.
        let final_round = ctx.find_round_mut(2).unwrap();
        final_round.status = RoundStatus::Active;
        for m in final_round.matches.iter_mut() {
            m.status = MatchStatus::Open;
        }
        let effect = confirm_match(&engine, &mut ctx, &cfg, &final_id);
        assert!(effect.tournament_complete);
        assert_eq!(effect.advancement, None);
        assert!(engine.is_complete(&ctx, &cfg));
        assert_eq!(engine.champion(&ctx, &cfg).as_ref().map(|p| p.as_str()), Some("p1"));

    }

    fn confirm_result_of(ctx: &EngineContext, match_id: &MatchId) -> ConfirmedOutcome {
        let m = ctx.find_match(match_id).expect("match exists");
        ConfirmedOutcome {
            match_id: m.id.clone(),
            round_number: m.round_number,
            stage: m.stage,
            match_index: m.match_index,
            seats: m.seats.clone(),
            winner_id: m.seats[0].participant_id.clone(),
            source: ResolvedBy::DualConfirm,
            next_match_id: m.next_match_id.clone(),
            next_slot: m.next_slot,
        }
    }

    #[test]
    fn single_elim_balanced_tree_and_completion() {
        // AC-N6: five entrants -> field 8, three rounds, 4 + 2 + 1 matches, three top-seed
        // BYEs; the store-ordered completion runs the whole tree to a champion.
        let engine = SingleEliminationEngine;
        let cfg = FormatConfig::SingleElimination;
        let mut ctx = ctx_with_seeds(5);
        let plans = engine.plan_initial(&ctx, &cfg).unwrap();
        let total_matches: usize = plans.iter().map(|r| r.matches.len()).sum();
        assert_eq!(total_matches, 7);
        assert_eq!(plans.len(), 3);
        apply_plans(&mut ctx, &plans);
        // BYEs: field 8 - 5 present = 3, to seeds 1, 2, 3.
        let bye_winners: Vec<&str> = ctx
            .find_round(1)
            .unwrap()
            .matches
            .iter()
            .filter(|m| m.status == MatchStatus::Bye)
            .filter_map(|m| m.winner_id.as_ref().map(|p| p.as_str()))
            .collect();
        assert_eq!(bye_winners, vec!["p1", "p2", "p3"]);
        assert_eq!(
            ctx.find_round(2).unwrap().matches.iter().map(|m| m.seats.len()).collect::<Vec<_>>(),
            vec![1, 2],
        );

        let mut complete = engine.is_complete(&ctx, &cfg);
        for _ in 0..16 {
            if complete {
                break;
            }
            let active = ctx
                .rounds
                .iter()
                .find(|r| r.status == RoundStatus::Active)
                .map(|r| r.number);
            let Some(active_number) = active else { break };
            let open: Vec<MatchId> = ctx
                .find_round(active_number)
                .unwrap()
                .matches
                .iter()
                .filter(|m| m.status == MatchStatus::Open)
                .map(|m| m.id.clone())
                .collect();
            for mid in &open {
                let effect = confirm_match(&engine, &mut ctx, &cfg, mid);
                if effect.tournament_complete {
                    complete = true;
                }
            }
            if complete {
                break;
            }
            if let Some(next) = ctx
                .rounds
                .iter_mut()
                .find(|r| r.status == RoundStatus::Scheduled)
            {
                next.status = RoundStatus::Active;
                for m in next.matches.iter_mut() {
                    if m.status == MatchStatus::Scheduled && m.seats.len() == 2 {
                        m.status = MatchStatus::Open;
                    }
                }
            }
        }
        assert!(complete, "the tree must complete to a champion");
        assert!(engine.is_complete(&ctx, &cfg));
        assert_eq!(engine.champion(&ctx, &cfg).as_ref().map(|p| p.as_str()), Some("p1"));
    }

    #[test]
    fn single_elim_placement_standings() {
        // Champion 1, final loser 2, semifinal losers share 3, quarterfinal losers share 5.
        let engine = SingleEliminationEngine;
        let cfg = FormatConfig::SingleElimination;
        let mut ctx = ctx_with_seeds(8);
        {
            let plans = engine.plan_initial(&ctx, &cfg).unwrap();
            apply_plans(&mut ctx, &plans);
        }
        let mut complete = false;
        for _ in 0..16 {
            if complete {
                break;
            }
            let active = ctx
                .rounds
                .iter()
                .find(|r| r.status == RoundStatus::Active)
                .map(|r| r.number);
            let Some(active_number) = active else { break };
            let open: Vec<MatchId> = ctx
                .find_round(active_number)
                .unwrap()
                .matches
                .iter()
                .filter(|m| m.status == MatchStatus::Open)
                .map(|m| m.id.clone())
                .collect();
            for mid in &open {
                let effect = confirm_match(&engine, &mut ctx, &cfg, mid);
                if effect.tournament_complete {
                    complete = true;
                }
            }
            if let Some(next) = ctx
                .rounds
                .iter_mut()
                .find(|r| r.status == RoundStatus::Scheduled)
            {
                next.status = RoundStatus::Active;
                for m in next.matches.iter_mut() {
                    if m.status == MatchStatus::Scheduled && m.seats.len() == 2 {
                        m.status = MatchStatus::Open;
                    }
                }
            }
        }
        assert!(complete);
        let rows = engine.standings(&ctx, &cfg);
        let rank_of = |name: &str| -> u32 {
            rows.iter()
                .find(|r| r.participant_id.as_str() == name)
                .map(|r| r.rank)
                .unwrap()
        };
        // Bracket [1, 8, 4, 5, 2, 7, 3, 6] with slot-0 winners: champion p1, final loser p2,
        // semifinal losers p4 and p3, quarterfinal losers p8, p5, p7, p6.
        assert_eq!(rank_of("p1"), 1);
        assert_eq!(rank_of("p2"), 2);
        assert_eq!(rank_of("p4"), 3);
        assert_eq!(rank_of("p3"), 3);
        assert_eq!(rank_of("p8"), 5);
        assert_eq!(rank_of("p5"), 5);
        assert_eq!(rank_of("p7"), 5);
        assert_eq!(rank_of("p6"), 5);
        // Ordered rank asc then seed asc.
        let order: Vec<&str> = rows.iter().map(|r| r.participant_id.as_str()).collect();
        assert_eq!(order, vec!["p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8"]);
    }

    #[test]
    fn swiss_top_cut_full_event_deterministic() {
        // AC-N5: running the same event twice through the pure engine (plan_initial,
        // validate_result per confirmed match, plan_next for round generation and the
        // auto-clamped top cut) produces byte-identical transcripts.
        let a = simulate_swiss_event(6, Some(2), Some(4));
        let b = simulate_swiss_event(6, Some(2), Some(4));
        assert_eq!(a, b, "the full Swiss + top cut event must be byte-identical across runs");
        // Sanity: the transcript carries the whole shape (2 Swiss rounds + a cut-of-4 tree,
        // completed, with a champion).
        let parsed: serde_json::Value = serde_json::from_str(&a).unwrap();
        assert_eq!(parsed["complete"], true);
        let plans = parsed["plans"].as_array().unwrap();
        // Round 1 (3 matches), round 2 (3 matches), cut round 3 (2 matches), cut final (1).
        assert_eq!(plans.len(), 4);
        assert_eq!(plans[0]["matches"].as_array().unwrap().len(), 3);
        assert_eq!(plans[2]["stage"], "TOP_CUT");
        assert!(parsed["champion"].is_string(), "a champion must be crowned");

        // A second configuration (odd field with BYEs, no top cut) is equally deterministic
        // and completes without a top cut.
        let c = simulate_swiss_event(5, Some(2), None);
        let d = simulate_swiss_event(5, Some(2), None);
        assert_eq!(c, d);
        let parsed_c: serde_json::Value = serde_json::from_str(&c).unwrap();
        assert_eq!(parsed_c["complete"], true);
        assert!(parsed_c["champion"].is_string());
    }
}
