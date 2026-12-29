//! Canonical domain types for HomeBracket Wave 1.
//!
//! Every enum here is wire-canonical: serde serializes variants as UPPER_SNAKE_CASE, matching
//! web/src/contracts.ts and the SQLite CHECK constraints letter for letter
//! (spec-homebracket.md rulings C1 and C3). The match status machine is the closed C3 machine:
//! CONFIRMED, BYE and VOIDED matches are terminal for everyone, including the organizer.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Wire-canonical enums (UPPER_SNAKE_CASE on the wire)
// ---------------------------------------------------------------------------

/// Tournament format: SWISS_TOP_CUT | SINGLE_ELIMINATION.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Format {
    SwissTopCut,
    SingleElimination,
}

/// Tournament lifecycle (C3): LOBBY | IN_PROGRESS | COMPLETED.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TournamentStatus {
    Lobby,
    InProgress,
    Completed,
}

/// Round stage (C3): SWISS | TOP_CUT | ELIMINATION.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RoundStage {
    Swiss,
    TopCut,
    Elimination,
}

/// Round status: SCHEDULED (created, not yet playable) | ACTIVE | COMPLETED.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RoundStatus {
    Scheduled,
    Active,
    Completed,
}

/// Match status (C3).
///
/// SCHEDULED = created but not reportable (future round or incomplete seats); OPEN = zero
/// submissions in the ACTIVE round; PENDING_CONFIRM = one unconfirmed submission awaiting the
/// opponent; DISPUTED = conflicting submissions; CONFIRMED / BYE / VOIDED are terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MatchStatus {
    Scheduled,
    Open,
    PendingConfirm,
    Disputed,
    Confirmed,
    Bye,
    Voided,
}

/// How a resolved match was decided (C3): DUAL_CONFIRM | ADMIN_OVERRIDE | BYE.
///
/// A drop-forfeit is CONFIRMED with ADMIN_OVERRIDE plus the FORFEIT_AWARDED audit action; the
/// retired ADMIN_FORFEIT value does not exist on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ResolvedBy {
    DualConfirm,
    AdminOverride,
    Bye,
}

/// Participant lifecycle: REGISTERED | ACTIVE | DROPPED.
///
/// Pairing, reporting and the top cut only ever accept ACTIVE participants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ParticipantStatus {
    Registered,
    Active,
    Dropped,
}

/// Result outcome (C1): WIN | LOSS only. One match point per win, zero per loss, and a BYE
/// counts as one win. Draws do not exist in Wave 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    Win,
    Loss,
}

// ---------------------------------------------------------------------------
// Externally visible ids (strict lowercase UUIDv7 strings; see validation::validate_uuid_v7)
// ---------------------------------------------------------------------------

macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Tournament id (UUIDv7).
    TournamentId
);
string_id!(
    /// Round id (UUIDv7).
    RoundId
);
string_id!(
    /// Match id (UUIDv7).
    MatchId
);
string_id!(
    /// Participant id (UUIDv7).
    ParticipantId
);

// ---------------------------------------------------------------------------
// C3 match state machine
// ---------------------------------------------------------------------------

/// Events that drive a match through the closed C3 machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MatchEvent {
    /// ROUND_ACTIVATED (system): prior round COMPLETED, seats full.
    RoundActivated,
    /// REPORT by a seated participant.
    ReportSubmitted,
    /// CANCEL_SUBMIT by the holder of the pending vote.
    CancelSubmit,
    /// Second report agrees with the first: DUAL_CONFIRM.
    ConfirmedAgreement,
    /// Second report disagrees: DISPUTED.
    Disagreement,
    /// Organizer resolve with a reason: ADMIN_OVERRIDE.
    AdminResolved,
    /// Organizer drop of a seated participant: forfeit, ADMIN_OVERRIDE.
    ForfeitAwarded,
    /// Forced conclusion of an unresolved match.
    ForcedVoid,
}

/// Refusal for an event the C3 machine does not list in the current status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StateError {
    #[error("match status {from:?} refuses event {event:?}")]
    InvalidTransition { from: MatchStatus, event: MatchEvent },
}

impl MatchStatus {
    /// CONFIRMED, BYE and VOIDED never transition again (C3: terminal for everyone).
    pub fn is_terminal(self) -> bool {
        matches!(self, MatchStatus::Confirmed | MatchStatus::Bye | MatchStatus::Voided)
    }

    /// A match accepts a report iff it is OPEN or PENDING_CONFIRM.
    pub fn is_reportable(self) -> bool {
        matches!(self, MatchStatus::Open | MatchStatus::PendingConfirm)
    }

    /// A resolved match carries a winner (BYE resolves to its single seat).
    pub fn is_resolved(self) -> bool {
        matches!(self, MatchStatus::Confirmed | MatchStatus::Bye)
    }

    /// Apply one C3 event; every unlisted (status, event) pair is refused.
    pub fn transition(self, event: MatchEvent) -> Result<MatchStatus, StateError> {
        use MatchEvent::*;
        use MatchStatus::*;
        let next = match (self, event) {
            (Scheduled, RoundActivated) => Open,
            (Open, ReportSubmitted) => PendingConfirm,
            (PendingConfirm, ReportSubmitted) => PendingConfirm, // second vote: agree/disagree decides
            (PendingConfirm, CancelSubmit) => Open,
            (PendingConfirm, ConfirmedAgreement) => Confirmed,
            (PendingConfirm, Disagreement) => Disputed,
            (Open, AdminResolved) | (PendingConfirm, AdminResolved) | (Disputed, AdminResolved) => Confirmed,
            (Open, ForfeitAwarded) | (PendingConfirm, ForfeitAwarded) | (Disputed, ForfeitAwarded) => Confirmed,
            (Open, ForcedVoid) | (PendingConfirm, ForcedVoid) | (Disputed, ForcedVoid) => Voided,
            (other, event) => return Err(StateError::InvalidTransition { from: other, event }),
        };
        Ok(next)
    }
}

// ---------------------------------------------------------------------------
// Engine record types (hb-store builds these from committed rows inside its transaction)
// ---------------------------------------------------------------------------

/// One seat of a match: slot 0 or 1. A BYE match has exactly one seat (slot 0).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatPlan {
    pub slot: u8,
    pub participant_id: ParticipantId,
}

/// A participant as the engines see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entrant {
    pub participant_id: ParticipantId,
    /// 1 = first seed; unique per tournament.
    pub seed: u32,
    pub status: ParticipantStatus,
    /// Eligible for round r when entry_round <= r (late join / re-enter sit out the round).
    pub entry_round: u32,
    /// Mirror of the "any prior round contains a BYE match" fact; engines derive the
    /// authoritative value from the persisted rounds.
    pub has_bye: bool,
}

/// A persisted match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchRecord {
    pub id: MatchId,
    pub round_number: u32,
    pub stage: RoundStage,
    /// 0-based position within the round; also board order.
    pub match_index: u32,
    pub status: MatchStatus,
    pub seats: Vec<SeatPlan>,
    pub winner_id: Option<ParticipantId>,
    /// Elimination / top-cut tree link (None for Swiss regular rounds).
    pub next_match_id: Option<MatchId>,
    /// Target seat of the tree link: 0 or 1.
    pub next_slot: Option<u8>,
}

/// A persisted round; rounds are ordered by number ascending in EngineContext.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoundRecord {
    pub id: RoundId,
    pub number: u32,
    pub stage: RoundStage,
    pub status: RoundStatus,
    pub matches: Vec<MatchRecord>,
}

/// The full deterministic input of every engine call. Same context + same outcomes always
/// yield byte-identical plans.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineContext {
    pub tournament_id: TournamentId,
    /// tournaments.seed, persisted for deterministic replay/audit.
    pub seed: u64,
    pub status: TournamentStatus,
    /// Resolved planned Swiss rounds (0 while unresolved; engines fall back to the config).
    pub round_count: u32,
    /// Configured top cut (2/4/8); None or Some(0) means no top cut.
    pub top_cut_size: Option<u32>,
    /// Highest persisted round number.
    pub current_round: u32,
    /// ALL participants, including DROPPED and future entry_round.
    pub entrants: Vec<Entrant>,
    /// Persisted rounds ordered by number ascending.
    pub rounds: Vec<RoundRecord>,
}

impl EngineContext {
    /// ACTIVE entrants (pairing, reporting and the top cut only ever see ACTIVE).
    pub fn active_entrants(&self) -> impl Iterator<Item = &Entrant> + '_ {
        self.entrants.iter().filter(|e| e.status == ParticipantStatus::Active)
    }

    pub fn active_count(&self) -> usize {
        self.active_entrants().count()
    }

    /// Entrants eligible to play round: ACTIVE and entry_round <= round.
    pub fn eligible(&self, round: u32) -> Vec<&Entrant> {
        self.entrants
            .iter()
            .filter(|e| e.status == ParticipantStatus::Active && e.entry_round <= round)
            .collect()
    }

    pub fn entrant(&self, id: &ParticipantId) -> Option<&Entrant> {
        self.entrants.iter().find(|e| &e.participant_id == id)
    }

    pub fn find_match(&self, id: &MatchId) -> Option<&MatchRecord> {
        self.rounds.iter().flat_map(|r| r.matches.iter()).find(|m| &m.id == id)
    }

    pub fn find_round(&self, number: u32) -> Option<&RoundRecord> {
        self.rounds.iter().find(|r| r.number == number)
    }

    pub fn find_match_mut(&mut self, id: &MatchId) -> Option<&mut MatchRecord> {
        self.rounds
            .iter_mut()
            .flat_map(|r| r.matches.iter_mut())
            .find(|m| &m.id == id)
    }

    pub fn find_round_mut(&mut self, number: u32) -> Option<&mut RoundRecord> {
        self.rounds.iter_mut().find(|r| r.number == number)
    }

    /// Participants holding a BYE match in any persisted round (the BYE selector prefers
    /// entrants without a prior BYE).
    pub fn participants_with_bye(&self) -> std::collections::BTreeSet<ParticipantId> {
        self.rounds
            .iter()
            .flat_map(|r| r.matches.iter())
            .filter(|m| m.status == MatchStatus::Bye)
            .filter_map(|m| m.seats.first().map(|s| s.participant_id.clone()))
            .collect()
    }

    /// Canonical unordered pair key of two participants.
    pub fn pair_key(a: &ParticipantId, b: &ParticipantId) -> (ParticipantId, ParticipantId) {
        if a <= b {
            (a.clone(), b.clone())
        } else {
            (b.clone(), a.clone())
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_enums_serialize_as_upper_snake_wire_values() {
        let cases: Vec<(serde_json::Value, serde_json::Value)> = vec![
            (json!(Format::SwissTopCut), json!("SWISS_TOP_CUT")),
            (json!(Format::SingleElimination), json!("SINGLE_ELIMINATION")),
            (json!(TournamentStatus::Lobby), json!("LOBBY")),
            (json!(TournamentStatus::InProgress), json!("IN_PROGRESS")),
            (json!(TournamentStatus::Completed), json!("COMPLETED")),
            (json!(RoundStage::Swiss), json!("SWISS")),
            (json!(RoundStage::TopCut), json!("TOP_CUT")),
            (json!(RoundStage::Elimination), json!("ELIMINATION")),
            (json!(RoundStatus::Scheduled), json!("SCHEDULED")),
            (json!(RoundStatus::Active), json!("ACTIVE")),
            (json!(RoundStatus::Completed), json!("COMPLETED")),
            (json!(MatchStatus::Scheduled), json!("SCHEDULED")),
            (json!(MatchStatus::Open), json!("OPEN")),
            (json!(MatchStatus::PendingConfirm), json!("PENDING_CONFIRM")),
            (json!(MatchStatus::Disputed), json!("DISPUTED")),
            (json!(MatchStatus::Confirmed), json!("CONFIRMED")),
            (json!(MatchStatus::Bye), json!("BYE")),
            (json!(MatchStatus::Voided), json!("VOIDED")),
            (json!(ResolvedBy::DualConfirm), json!("DUAL_CONFIRM")),
            (json!(ResolvedBy::AdminOverride), json!("ADMIN_OVERRIDE")),
            (json!(ResolvedBy::Bye), json!("BYE")),
            (json!(ParticipantStatus::Registered), json!("REGISTERED")),
            (json!(ParticipantStatus::Active), json!("ACTIVE")),
            (json!(ParticipantStatus::Dropped), json!("DROPPED")),
            (json!(Outcome::Win), json!("WIN")),
            (json!(Outcome::Loss), json!("LOSS")),
        ];
        for (value, wire) in cases {
            assert_eq!(value, wire, "enum wire value must be UPPER_SNAKE_CASE");
        }
    }

    #[test]
    fn t3_state_machine_rejects_second_resolution() {
        // A resolved match never transitions again and every unlisted event is refused (C3, T3).
        let all_events = [
            MatchEvent::RoundActivated,
            MatchEvent::ReportSubmitted,
            MatchEvent::CancelSubmit,
            MatchEvent::ConfirmedAgreement,
            MatchEvent::Disagreement,
            MatchEvent::AdminResolved,
            MatchEvent::ForfeitAwarded,
            MatchEvent::ForcedVoid,
        ];
        for terminal in [MatchStatus::Confirmed, MatchStatus::Bye, MatchStatus::Voided] {
            for event in all_events {
                assert!(
                    terminal.transition(event).is_err(),
                    "terminal status {terminal:?} must refuse {event:?}"
                );
            }
        }
        // The happy C3 path: SCHEDULED -> OPEN -> PENDING_CONFIRM -> CONFIRMED.
        let m = MatchStatus::Scheduled
            .transition(MatchEvent::RoundActivated)
            .unwrap()
            .transition(MatchEvent::ReportSubmitted)
            .unwrap();
        assert_eq!(m, MatchStatus::PendingConfirm);
        assert_eq!(m.transition(MatchEvent::ConfirmedAgreement).unwrap(), MatchStatus::Confirmed);
        // Cancel-submit only rewinds PENDING_CONFIRM.
        assert_eq!(
            MatchStatus::PendingConfirm.transition(MatchEvent::CancelSubmit).unwrap(),
            MatchStatus::Open
        );
        assert!(MatchStatus::Open.transition(MatchEvent::CancelSubmit).is_err());
        // Disagreement enters DISPUTED; only the organizer leaves it.
        assert_eq!(
            MatchStatus::PendingConfirm.transition(MatchEvent::Disagreement).unwrap(),
            MatchStatus::Disputed
        );
        assert!(MatchStatus::Disputed.transition(MatchEvent::ReportSubmitted).is_err());
        assert!(MatchStatus::Disputed.transition(MatchEvent::CancelSubmit).is_err());
        assert_eq!(
            MatchStatus::Disputed.transition(MatchEvent::AdminResolved).unwrap(),
            MatchStatus::Confirmed
        );
        // A future-round match is not reportable; only OPEN / PENDING_CONFIRM accept reports.
        assert!(MatchStatus::Scheduled.transition(MatchEvent::ReportSubmitted).is_err());
        assert!(!MatchStatus::Scheduled.is_reportable());
        assert!(MatchStatus::Open.is_reportable());
        assert!(MatchStatus::PendingConfirm.is_reportable());
        assert!(!MatchStatus::Disputed.is_reportable());
    }
}
