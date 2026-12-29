//! Standings, match points and the locked tiebreaker chain.
//!
//! Chain (spec-homebracket.md, Engine section): Match Points desc -> OMW% desc -> OOMW% desc ->
//! Head-to-Head among tied players -> Seed asc. Rulings seal the details:
//! - C1: one match point per win, zero per loss, a BYE scores exactly one point
//!   (match_points = wins + byes) and is never also counted as a win.
//! - C6: BYE rounds are excluded from the opponent list and every real opponent's match-win%
//!   is floored at 1/3; a player with no real opponents sits at exactly 1/3.
//! - H2H applies only when exactly two participants are tied on the first three criteria and
//!   have met exactly once; for three or more tied players it is skipped entirely.
//!
//! Pairing and ranking use exact fractions ([Fraction]); only DTO percentages are rounded
//! (half-up, two decimals), so comparisons are epsilon-free by construction.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::cmp::Ordering;

use crate::domain::{Entrant, EngineContext, MatchStatus, ParticipantId, ParticipantStatus, RoundRecord};

/// Exact rational number (den > 0, always reduced). Derives Eq/Hash legally because the
/// reduced representation is unique; Ord compares by cross-multiplication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Fraction {
    num: i64,
    den: i64,
}

impl Fraction {
    pub const ZERO: Fraction = Fraction { num: 0, den: 1 };
    pub const ONE: Fraction = Fraction { num: 1, den: 1 };
    pub const ONE_THIRD: Fraction = Fraction { num: 1, den: 3 };

    /// Reduced fraction; a negative denominator is normalized onto the numerator.
    pub fn new(num: i64, den: i64) -> Fraction {
        assert!(den != 0, "fraction denominator must be non-zero");
        let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
        let g = gcd(num.unsigned_abs(), den.unsigned_abs()).max(1) as i64;
        Fraction { num: num / g, den: den / g }
    }

    pub fn num(&self) -> i64 {
        self.num
    }

    pub fn den(&self) -> i64 {
        self.den
    }

    pub fn add(self, other: Fraction) -> Fraction {
        Fraction::new(
            self.num.checked_mul(other.den).unwrap() + other.num.checked_mul(self.den).unwrap(),
            self.den.checked_mul(other.den).unwrap(),
        )
    }

    /// Mean of the fractions; an empty input yields exactly ONE_THIRD (the C6 floor, which is
    /// also the no-real-opponents value).
    pub fn mean(values: &[Fraction]) -> Fraction {
        if values.is_empty() {
            return Fraction::ONE_THIRD;
        }
        let mut sum = Fraction::ZERO;
        for v in values {
            sum = sum.add(*v);
        }
        Fraction::new(sum.num, sum.den * values.len() as i64)
    }

    /// max(self, floor) - the C6 1/3 floor of a real opponent's percentage.
    pub fn floored_at(self, floor: Fraction) -> Fraction {
        if self < floor {
            floor
        } else {
            self
        }
    }

    /// Percentage with two decimals, rounded half up (e.g. 1/3 -> 33.33, 2/3 -> 66.67).
    pub fn to_pct(self) -> f64 {
        // round_half_up(num * 10000 / den): double the numerator, add the denominator,
        // integer-divide by twice the denominator.
        let scaled =
            ((self.num as i128) * 20_000 + self.den as i128) / ((self.den as i128) * 2);
        scaled as f64 / 100.0
    }
}

impl Ord for Fraction {
    fn cmp(&self, other: &Self) -> Ordering {
        // Denominators are positive, so cross-multiplication preserves the order.
        (self.num * other.den).cmp(&(other.num * self.den))
    }
}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A participant's confirmed-record tally. A BYE adds one to `byes` ONLY (never to
/// `wins`, so it is worth exactly one match point and never inflates the match-win
/// percentage) and never enters opponents (C6); VOIDED, DISPUTED, PENDING_CONFIRM, OPEN and
/// SCHEDULED matches score nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tally {
    wins: u32,
    losses: u32,
    byes: u32,
    opponents: BTreeMap<ParticipantId, u32>, // opponent -> meetings in confirmed matches
}

impl Tally {
    /// C1: match_points = wins + byes - exactly one point per real win and exactly one
    /// per BYE, zero per loss. A BYE is not a win, so it is never double-counted.
    fn match_points(&self) -> u32 {
        self.wins + self.byes
    }
}

/// C1 sealed: one point per win, exactly one point per BYE, losses score nothing.
pub fn match_points_of(wins: u32, byes: u32) -> u32 {
    wins + byes
}

fn tallies(rounds: &[RoundRecord]) -> BTreeMap<ParticipantId, Tally> {
    let mut out: BTreeMap<ParticipantId, Tally> = BTreeMap::new();
    for round in rounds {
        for m in &round.matches {
            match m.status {
                MatchStatus::Confirmed => {
                    let Some(winner) = m.winner_id.as_ref() else { continue };
                    let losers: Vec<ParticipantId> = m
                        .seats
                        .iter()
                        .map(|s| s.participant_id.clone())
                        .filter(|p| p != winner)
                        .collect();
                    {
                        let w = out.entry(winner.clone()).or_default();
                        w.wins += 1;
                    }
                    for loser in losers {
                        {
                            let l = out.entry(loser.clone()).or_default();
                            l.losses += 1;
                        }
                        {
                            let w = out.entry(winner.clone()).or_default();
                            *w.opponents.entry(loser.clone()).or_insert(0) += 1;
                        }
                        {
                            let l = out.entry(loser.clone()).or_default();
                            *l.opponents.entry(winner.clone()).or_insert(0) += 1;
                        }
                    }
                }
                MatchStatus::Bye => {
                    // A BYE earns its holder exactly one match point (via `byes`) and is
                    // excluded from the opponent list (C6). It must NOT also increment
                    // `wins`: match_points = wins + byes would then be 2 and mwp() would
                    // treat the phantom round as a real win (B3).
                    if let Some(holder) = m.seats.first() {
                        let t = out.entry(holder.participant_id.clone()).or_default();
                        t.byes += 1;
                    }
                }
                MatchStatus::Scheduled
                | MatchStatus::Open
                | MatchStatus::PendingConfirm
                | MatchStatus::Disputed
                | MatchStatus::Voided => {}
            }
        }
    }
    out
}

/// Match-win percentage of one player over their confirmed non-BYE matches (BYEs live
/// only in `byes`, never in `wins`/`losses`), exactly 1/3 when they have no such games
/// (C6). Every real opponent's value is floored at 1/3 by the caller.
fn mwp(t: &Tally) -> Fraction {
    let played = t.wins + t.losses;
    if played == 0 {
        Fraction::ONE_THIRD
    } else {
        Fraction::new(t.wins as i64, played as i64)
    }
}

/// OMW%: mean over distinct played opponents of max(MWP(opponent), 1/3); no opponents -> 1/3.
fn omw(t: &Tally, mwps: &BTreeMap<ParticipantId, Fraction>) -> Fraction {
    if t.opponents.is_empty() {
        return Fraction::ONE_THIRD;
    }
    let parts: Vec<Fraction> = t
        .opponents
        .keys()
        .map(|o| mwps.get(o).copied().unwrap_or(Fraction::ONE_THIRD).floored_at(Fraction::ONE_THIRD))
        .collect();
    Fraction::mean(&parts)
}

/// Head-to-head: unordered pair -> winner, kept only when the pair met exactly once.
fn head_to_head(rounds: &[RoundRecord]) -> BTreeMap<(ParticipantId, ParticipantId), ParticipantId> {
    let mut meetings: BTreeMap<(ParticipantId, ParticipantId), (u32, Option<ParticipantId>)> =
        BTreeMap::new();
    for round in rounds {
        for m in &round.matches {
            if m.status != MatchStatus::Confirmed {
                continue;
            }
            let Some(winner) = m.winner_id.as_ref() else { continue };
            let seats: Vec<&ParticipantId> = m.seats.iter().map(|s| &s.participant_id).collect();
            if seats.len() != 2 || seats[0] == seats[1] {
                continue;
            }
            let key = EngineContext::pair_key(&seats[0], &seats[1]);
            let entry = meetings.entry(key).or_insert((0, None));
            entry.0 += 1;
            entry.1 = Some(winner.clone());
        }
    }
    meetings
        .into_iter()
        .filter(|(_, (count, _))| *count == 1)
        .map(|(pair, (_, winner))| (pair, winner.expect("single meeting has a winner")))
        .collect()
}

/// A ranked standings row (exact fractions; DTO percentages are derived at serialization).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub participant_id: ParticipantId,
    pub seed: u32,
    pub status: ParticipantStatus,
    pub rank: u32,
    pub match_points: u32,
    pub wins: u32,
    pub losses: u32,
    pub byes: u32,
    /// Exact OMW fraction 0..1 (floored per opponent at 1/3).
    pub omw: Fraction,
    /// Exact OOMW fraction 0..1 (floored per opponent at 1/3).
    pub oomw: Fraction,
}

/// Swiss-style standings over every persisted round (Swiss and top-cut matches both
/// contribute; spec 02 section 4.3). Every entrant is ranked; DROPPED entrants keep a frozen
/// record and stay ranked but are never eligible for the top cut.
pub fn swiss_standings(ctx: &EngineContext) -> Vec<Standing> {
    swiss_standings_for(&ctx.entrants, &ctx.rounds)
}

pub fn swiss_standings_for(entrants: &[Entrant], rounds: &[RoundRecord]) -> Vec<Standing> {
    let tallies = tallies(rounds);
    let mwps: BTreeMap<ParticipantId, Fraction> = tallies
        .iter()
        .map(|(id, t)| (id.clone(), mwp(t)))
        .collect();
    let omws: BTreeMap<ParticipantId, Fraction> = tallies
        .iter()
        .map(|(id, t)| (id.clone(), omw(t, &mwps)))
        .collect();

    let mut rows: Vec<Standing> = entrants
        .iter()
        .map(|e| {
            let t = tallies.get(&e.participant_id).cloned().unwrap_or_default();
            let omw = omw(&t, &mwps);
            let oomw = if t.opponents.is_empty() {
                Fraction::ONE_THIRD
            } else {
                let parts: Vec<Fraction> = t
                    .opponents
                    .keys()
                    .map(|o| {
                        omws.get(o).copied().unwrap_or(Fraction::ONE_THIRD)
                            .floored_at(Fraction::ONE_THIRD)
                    })
                    .collect();
                Fraction::mean(&parts)
            };
            Standing {
                participant_id: e.participant_id.clone(),
                seed: e.seed,
                status: e.status,
                rank: 0,
                match_points: t.match_points(),
                wins: t.wins,
                losses: t.losses,
                byes: t.byes,
                omw,
                oomw,
            }
        })
        .collect();

    // Match Points desc -> OMW% desc -> OOMW% desc -> Seed asc (total: seeds are unique).
    rows.sort_by(|a, b| {
        b.match_points
            .cmp(&a.match_points)
            .then_with(|| b.omw.cmp(&a.omw))
            .then_with(|| b.oomw.cmp(&a.oomw))
            .then_with(|| a.seed.cmp(&b.seed))
    });

    // Head-to-head: only for a group of exactly two participants tied on criteria 1-3 that
    // met exactly once (the winner ranks higher). For 3+ ties the criterion is skipped and
    // the seed order stands.
    let h2h = head_to_head(rounds);
    let mut i = 0;
    while i < rows.len() {
        let mut j = i + 1;
        while j < rows.len()
            && rows[j].match_points == rows[i].match_points
            && rows[j].omw == rows[i].omw
            && rows[j].oomw == rows[i].oomw
        {
            j += 1;
        }
        if j - i == 2 {
            let pair = EngineContext::pair_key(&rows[i].participant_id, &rows[i + 1].participant_id);
            if let Some(winner) = h2h.get(&pair) {
                if *winner == rows[i + 1].participant_id {
                    rows.swap(i, i + 1);
                }
            }
        }
        i = j;
    }

    for (idx, row) in rows.iter_mut().enumerate() {
        row.rank = (idx + 1) as u32;
    }
    rows
}

/// Classic single-elimination placement standings (AC-N6): champion rank 1, final loser
/// rank 2, losers of tree round r share rank 1 + field_size / 2^r; players still alive carry
/// the provisional rank of the current round. Sorted rank asc then seed asc.
pub fn elimination_placement_standings(ctx: &EngineContext) -> Vec<Standing> {
    let mut rounds: Vec<&RoundRecord> = ctx.rounds.iter().collect();
    rounds.sort_by_key(|r| r.number);
    if rounds.is_empty() {
        return Vec::new();
    }
    let field_size = (rounds[0].matches.len() as u32) * 2;
    let last_idx = rounds.len() as u32; // 1-based index of the current/final round

    let final_round = rounds.last().expect("non-empty rounds");
    let mut champion = final_round
        .matches
        .iter()
        .find(|m| m.next_match_id.is_none())
        .and_then(|m| m.winner_id.clone());
    if champion.is_none() {
        // B11: when fewer than two ACTIVE entrants remain, the bracket can no longer
        // produce a played final; the last player standing is the champion.
        let active: Vec<&Entrant> = ctx
            .entrants
            .iter()
            .filter(|e| e.status == ParticipantStatus::Active)
            .collect();
        if let [only] = active.as_slice() {
            champion = Some(only.participant_id.clone());
        }
    }

    let mut rank_of: BTreeMap<ParticipantId, u32> = BTreeMap::new();
    for e in &ctx.entrants {
        let mut eliminated_at: Option<u32> = None;
        'rounds: for (idx, round) in rounds.iter().enumerate() {
            for m in &round.matches {
                if m.status != MatchStatus::Confirmed {
                    continue;
                }
                let Some(winner) = m.winner_id.as_ref() else { continue };
                let seated = m.seats.iter().any(|s| s.participant_id == e.participant_id);
                if seated && winner != &e.participant_id {
                    eliminated_at = Some(idx as u32 + 1);
                    break 'rounds;
                }
            }
        }
        let rank = if champion.as_ref() == Some(&e.participant_id) {
            1
        } else {
            let at = eliminated_at.unwrap_or(last_idx);
            1 + field_size / (1u32 << at)
        };
        rank_of.insert(e.participant_id.clone(), rank);
    }

    let tallies = tallies(&ctx.rounds);
    let mwps: BTreeMap<ParticipantId, Fraction> = tallies
        .iter()
        .map(|(id, t)| (id.clone(), mwp(t)))
        .collect();
    let mut rows: Vec<Standing> = ctx
        .entrants
        .iter()
        .map(|e| {
            let t = tallies.get(&e.participant_id).cloned().unwrap_or_default();
            Standing {
                rank: rank_of.get(&e.participant_id).copied().unwrap_or(last_idx + 1),
                match_points: t.match_points(),
                wins: t.wins,
                losses: t.losses,
                byes: t.byes,
                omw: omw(&t, &mwps),
                oomw: Fraction::ONE_THIRD,
                participant_id: e.participant_id.clone(),
                seed: e.seed,
                status: e.status,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.seed.cmp(&b.seed)));
    rows
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MatchId, MatchRecord, RoundId, RoundStage, RoundStatus, SeatPlan};

    fn pid(name: &str) -> ParticipantId {
        ParticipantId::new(name.to_string())
    }

    fn entrants(specs: &[(&str, u32)]) -> Vec<Entrant> {
        specs
            .iter()
            .map(|(name, seed)| Entrant {
                participant_id: pid(name),
                seed: *seed,
                status: ParticipantStatus::Active,
                entry_round: 1,
                has_bye: false,
            })
            .collect()
    }

    fn seat(slot: u8, name: &str) -> SeatPlan {
        SeatPlan { slot, participant_id: pid(name) }
    }

    fn confirmed(round: u32, index: u32, a: &str, b: &str, winner: &str) -> MatchRecord {
        MatchRecord {
            id: MatchId::new(format!("r{round}m{index}")),
            round_number: round,
            stage: RoundStage::Swiss,
            match_index: index,
            status: MatchStatus::Confirmed,
            seats: vec![seat(0, a), seat(1, b)],
            winner_id: Some(pid(winner)),
            next_match_id: None,
            next_slot: None,
        }
    }

    fn bye(round: u32, index: u32, holder: &str) -> MatchRecord {
        MatchRecord {
            id: MatchId::new(format!("r{round}m{index}")),
            round_number: round,
            stage: RoundStage::Swiss,
            match_index: index,
            status: MatchStatus::Bye,
            seats: vec![seat(0, holder)],
            winner_id: Some(pid(holder)),
            next_match_id: None,
            next_slot: None,
        }
    }

    fn one_round(matches: Vec<MatchRecord>) -> Vec<RoundRecord> {
        vec![RoundRecord {
            id: RoundId::new("round-1".to_string()),
            number: 1,
            stage: RoundStage::Swiss,
            status: RoundStatus::Completed,
            matches,
        }]
    }

    fn find<'a>(rows: &'a [Standing], name: &str) -> &'a Standing {
        rows.iter().find(|r| r.participant_id == pid(name)).expect("row present")
    }

    fn order(rows: &[Standing]) -> Vec<&str> {
        rows.iter().map(|r| r.participant_id.as_str()).collect()
    }

    #[test]
    fn match_points_are_one_per_win_and_bye_counts_as_a_win() {
        // C1: wins score 1, losses score 0, a BYE is worth exactly ONE win (one point);
        // draws do not exist. A BYE is recorded in `byes` only, never in `wins`.
        let specs = vec![("p", 1u32), ("q", 2u32), ("r", 3u32)];
        let es = entrants(&specs);
        let rounds = one_round(vec![confirmed(1, 0, "p", "q", "p"), bye(1, 1, "r")]);
        let rows = swiss_standings_for(&es, &rounds);
        let p = find(&rows, "p");
        let q = find(&rows, "q");
        let r = find(&rows, "r");
        assert_eq!((p.wins, p.losses, p.byes, p.match_points), (1, 0, 0, 1));
        assert_eq!((q.wins, q.losses, q.byes, q.match_points), (0, 1, 0, 0));
        // The BYE holder: zero real wins, one BYE, exactly ONE point (never two).
        assert_eq!((r.wins, r.losses, r.byes, r.match_points), (0, 0, 1, 1));
        // A BYE-only player has no real matches, so their own MWP sits at the 1/3 floor.
        assert_eq!(r.omw.to_pct(), 33.33, "no real opponents -> exactly 1/3");
        assert_eq!(match_points_of(3, 1), 4);
        assert_eq!(match_points_of(0, 5), 5);
        assert_eq!(match_points_of(4, 0), 4);
    }

    /// B3 regression: a 3-player Swiss with BYEs. A is the undefeated REAL winner (2
    /// points); B and C each hold one BYE plus one loss and must tie at exactly 1 point,
    /// never 2. A's only opponents are B and C, who have zero real wins, so OMW%(A) is
    /// the 1/3 floor -> 33.33%. Under the double-count bug a BYE was worth 2 points (B
    /// would tie A at 2) and leaked into MWP (OMW%(A) would read 50%).
    #[test]
    fn bye_is_exactly_one_point_and_never_a_real_win_three_player_swiss() {
        let specs = vec![("A", 1u32), ("B", 2u32), ("C", 3u32)];
        let es = entrants(&specs);
        // Round 1: A beats B, C takes the BYE. Round 2: A beats C, B takes the BYE.
        let rounds = vec![
            RoundRecord {
                id: RoundId::new("round-1".to_string()),
                number: 1,
                stage: RoundStage::Swiss,
                status: RoundStatus::Completed,
                matches: vec![confirmed(1, 0, "A", "B", "A"), bye(1, 1, "C")],
            },
            RoundRecord {
                id: RoundId::new("round-2".to_string()),
                number: 2,
                stage: RoundStage::Swiss,
                status: RoundStatus::Completed,
                matches: vec![confirmed(2, 0, "A", "C", "A"), bye(2, 1, "B")],
            },
        ];
        let rows = swiss_standings_for(&es, &rounds);
        let a = find(&rows, "A");
        let b = find(&rows, "B");
        let c = find(&rows, "C");
        // The undefeated real winner has two real wins = two points and ranks first.
        assert_eq!((a.wins, a.losses, a.byes, a.match_points), (2, 0, 0, 2));
        assert_eq!(a.rank, 1);
        // Each BYE holder: one real loss, one BYE, exactly ONE point - never two.
        for (label, holder) in [("B", b), ("C", c)] {
            assert_eq!(holder.wins, 0, "{label} has no real win");
            assert_eq!(holder.losses, 1, "{label} lost one real match");
            assert_eq!(holder.byes, 1, "{label} holds one BYE");
            assert_eq!(holder.match_points, 1, "{label}: a BYE is exactly one point, never two");
            assert!(holder.match_points < a.match_points, "{label} ranks behind the real winner");
        }
        // OMW%(A) = mean(MWP(B), MWP(C)); both are 0/1 floored at 1/3 -> 33.33%.
        assert_eq!(a.omw, Fraction::ONE_THIRD);
        assert_eq!(a.omw.to_pct(), 33.33);
        // BYE rounds never enter the opponent list (C6): nobody lists a BYE "opponent".
        assert_eq!(b.omw.to_pct(), 100.0, "B's only real opponent A is 2-0");
        assert_eq!(c.omw.to_pct(), 100.0, "C's only real opponent A is 2-0");
        assert_eq!(order(&rows), vec!["A", "B", "C"]);
    }

    #[test]
    fn tiebreak_order_and_floor() {
        // Scenario 1 (C6): BYE rounds stay out of the opponent list and winless opponents are
        // floored at 1/3. A (BYE + win vs B) must average B alone: OMW = MWP(B) = 1/2.
        // Under the retired phantom-opponent rule A would average mean(1/2, 1/3) = 5/12 and
        // tie Q; the locked exclusion keeps A at 1/2 so A ranks above Q on OMW.
        let specs = vec![
            ("A", 1u32),
            ("B", 2u32),
            ("C", 3u32),
            ("Q", 4u32),
            ("X", 5u32),
            ("Y", 6u32),
            ("D", 7u32),
            ("E", 8u32),
        ];
        let es = entrants(&specs);
        let rounds = one_round(vec![
            confirmed(1, 0, "A", "B", "A"),
            confirmed(1, 1, "Q", "X", "Q"),
            confirmed(1, 2, "Q", "Y", "Q"),
            confirmed(1, 3, "B", "C", "B"),
            confirmed(1, 4, "D", "E", "D"),
            bye(1, 5, "A"),
        ]);
        let rows = swiss_standings_for(&es, &rounds);
        assert_eq!(order(&rows), vec!["A", "Q", "B", "D", "X", "Y", "E", "C"]);
        assert_eq!(find(&rows, "A").omw.to_pct(), 50.0); // real opponent B only
        assert_eq!(find(&rows, "A").byes, 1);
        assert_eq!(find(&rows, "Q").omw.to_pct(), 33.33); // X and Y winless: floored 1/3
        assert_eq!(find(&rows, "D").omw.to_pct(), 33.33); // E winless: floored 1/3
        assert_eq!(find(&rows, "X").omw.to_pct(), 100.0); // real opponent Q is 2-0
        assert_eq!(find(&rows, "C").rank, 8);
        //
        // Scenario 2 (H2H): W1 and W2 tie on MP (1), OMW (2/3) and OOMW (2/3), met exactly
        // once and W1 won, so W1 ranks above W2 even though W2 holds the better seed.
        //   K: beat W1, beat W2            -> 2-0
        //   M: beat W1, lost W2, beat N    -> 2-1
        //   W1: beat W2, lost K, lost M    -> 1-2  (MP 1)
        //   W2: lost W1, lost K, beat M    -> 1-2  (MP 1)
        //   N: lost M                      -> 0-1
        // OMW(W1) = mean(MWP(W2), MWP(K), MWP(M)) = mean(1/3, 1, 2/3) = 2/3 = OMW(W2);
        // every OMW in this group is 2/3, so OOMW is 2/3 for both as well.
        let specs = vec![
            ("K", 1u32),
            ("W2", 2u32),
            ("M", 3u32),
            ("W1", 5u32),
            ("N", 4u32),
        ];
        let es = entrants(&specs);
        let rounds = one_round(vec![
            confirmed(1, 0, "K", "W1", "K"),
            confirmed(1, 1, "K", "W2", "K"),
            confirmed(1, 2, "M", "W1", "M"),
            confirmed(1, 3, "M", "W2", "W2"),
            confirmed(1, 4, "M", "N", "M"),
            confirmed(1, 5, "W1", "W2", "W1"),
        ]);
        let rows = swiss_standings_for(&es, &rounds);
        assert_eq!(order(&rows), vec!["K", "M", "W1", "W2", "N"]);
        let w1 = find(&rows, "W1");
        let w2 = find(&rows, "W2");
        assert_eq!(w1.match_points, w2.match_points);
        assert_eq!(w1.omw, w2.omw);
        assert_eq!(w1.omw.to_pct(), 66.67);
        assert_eq!(w1.oomw, w2.oomw);
        assert_eq!(w2.seed, 2); // better seed,
        assert_eq!(w1.seed, 5); // yet W1 ranks first on the head-to-head win
        assert_eq!(w1.rank, 3);
        assert_eq!(w2.rank, 4);
        //
        // Scenario 3: three tied players skip H2H entirely and fall through to seed ascending.
        let specs = vec![("Z3", 3u32), ("Z1", 1u32), ("Z2", 2u32), ("O2", 9u32)];
        let es = entrants(&specs);
        let rounds = one_round(vec![
            confirmed(1, 0, "Z1", "O2", "O2"),
            confirmed(1, 1, "Z2", "O2", "O2"),
            confirmed(1, 2, "Z3", "O2", "O2"),
        ]);
        let rows = swiss_standings_for(&es, &rounds);
        assert_eq!(order(&rows), vec!["O2", "Z1", "Z2", "Z3"]);
    }

    #[test]
    fn fraction_pct_rounds_half_up_two_decimals() {
        assert_eq!(Fraction::new(1, 3).to_pct(), 33.33);
        assert_eq!(Fraction::new(2, 3).to_pct(), 66.67);
        assert_eq!(Fraction::new(1, 8).to_pct(), 12.5);
        assert_eq!(Fraction::new(1, 6).to_pct(), 16.67);
        assert_eq!(Fraction::new(5, 9).to_pct(), 55.56);
        assert_eq!(Fraction::ONE.to_pct(), 100.0);
        assert_eq!(Fraction::ZERO.to_pct(), 0.0);
        // Exact-fraction comparisons need no epsilon.
        assert!(Fraction::new(1, 3) == Fraction::new(2, 6));
        assert!(Fraction::new(1, 3) < Fraction::new(34, 100));
        assert!(Fraction::new(1, 2) > Fraction::ONE_THIRD);
        assert_eq!(Fraction::ONE_THIRD, Fraction::ONE_THIRD.floored_at(Fraction::ONE_THIRD));
        assert_eq!(Fraction::new(1, 2), Fraction::new(1, 2).floored_at(Fraction::ONE_THIRD));
        assert_eq!(Fraction::mean(&[]), Fraction::ONE_THIRD);
        assert_eq!(Fraction::mean(&[Fraction::ONE, Fraction::ZERO]), Fraction::new(1, 2));
    }
}
