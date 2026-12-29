import type { Meta, StoryObj } from "@storybook/react-vite";
import { ParticipantPass } from "./ParticipantPass";
import { RecoveryPage } from "./RecoveryPage";
import type {
  MatchView,
  ParticipantSessionView,
  ParticipantView,
  RoundView,
  SnapshotEnvelope,
  StandingRow,
  TournamentSnapshot,
  TournamentView,
} from "../contracts";

/**
 * Canon participant-pass stories (03-design-spec 11.2). Every story renders
 * from a real DTO-shaped envelope via previewSnapshot — zero network calls,
 * zero sockets. Story IDs:
 *   participant-pass--join-disclosure
 *   participant-pass--live-match-confirm
 *   participant-pass--bye-and-recovery
 */

const NOW = 1_800_000_000_000;
const RECOVERY_SAMPLE_CODE = "AbCdEfGhIjKlMnOpQrStUvWxYz012345";

/**
 * Gallery-only compaction for the bye-and-recovery fixture board: the three
 * mobile states must all be visible inside a single 390x844 capture. These
 * rules are scoped to the story wrapper and never ship in the app bundle.
 */
const GALLERY_CSS = `
  .pp-gallery .pass-masthead { display: none !important; }
  .pp-gallery .participant-pass,
  .pp-gallery .recovery-page {
    gap: 8px !important;
    max-width: 100% !important;
  }
  .pp-gallery .pass-card,
  .pp-gallery .recovery-confirm-card,
  .pp-gallery .dead-end-card {
    padding: 10px 12px !important;
    gap: 8px !important;
    box-shadow: var(--chip) !important;
  }
  .pp-gallery .surface-title,
  .pp-gallery h1 {
    font-size: 22px !important;
    line-height: 1 !important;
  }
  .pp-gallery .pass-card .pass-hint,
  .pp-gallery .recovery-confirm-card > .pass-hint,
  .pp-gallery .dead-end-card > .pass-hint {
    display: none !important;
  }
  .pp-gallery .pass-hero {
    padding: 8px !important;
    gap: 4px !important;
  }
  .pp-gallery .bye-plate {
    min-height: 40px !important;
    padding: 6px 10px !important;
    font-size: 15px !important;
    line-height: 20px !important;
  }
  .pp-gallery .recovery-confirm-card > p,
  .pp-gallery .dead-end-card > p {
    font-size: 13px !important;
    line-height: 18px !important;
  }
  .pp-gallery .eyebrow {
    font-size: 11px !important;
  }
  .pp-gallery .dead-end-card > a.btn + a.btn {
    display: none !important;
  }
`;

function participant(
  id: string,
  displayName: string,
  seed: number,
  status: ParticipantView["status"] = "ACTIVE",
): ParticipantView {
  return {
    id,
    display_name: displayName,
    seed,
    status,
    entry_round: 1,
    joined_at: NOW - 3_600_000,
    dropped_at: status === "DROPPED" ? NOW - 60_000 : null,
  };
}

function baseTournament(overrides: Partial<TournamentView> = {}): TournamentView {
  return {
    id: "t-pass",
    name: "Friday Night Dice Throne",
    series_tag: "Dice Throne",
    format: "SWISS_TOP_CUT",
    state: "IN_PROGRESS",
    registration_open: false,
    round_count: 3,
    top_cut_size: 4,
    current_round: 2,
    max_participants: 32,
    revision: 12,
    created_at: NOW - 86_400_000,
    started_at: NOW - 3_600_000,
    completed_at: null,
    credential_purged_at: null,
    ...overrides,
  };
}

function matchView(overrides: Partial<MatchView> = {}): MatchView {
  return {
    id: "m-1",
    round_id: "r-2",
    round_number: 2,
    match_index: 0,
    table_number: 1,
    status: "OPEN",
    seats: [
      { slot: 0, participant_id: "p-maya" },
      { slot: 1, participant_id: "p-sam" },
    ],
    next_match_id: null,
    next_slot: null,
    winner_id: null,
    resolved_by: null,
    completed_at: null,
    submission_count: 0,
    my_submission: null,
    ...overrides,
  };
}

function roundView(
  id: string,
  number: number,
  status: RoundView["status"],
  matches: MatchView[],
): RoundView {
  return {
    id,
    number,
    stage: "SWISS",
    status,
    forced_rematch: false,
    created_at: NOW - 900_000,
    completed_at: status === "COMPLETED" ? NOW - 300_000 : null,
    matches,
  };
}

function standingRow(
  participantId: string,
  displayName: string,
  seed: number,
  rank: number,
  wins: number,
  losses: number,
  points: number,
  omw: number,
): StandingRow {
  return {
    rank,
    participant_id: participantId,
    display_name: displayName,
    seed,
    status: "ACTIVE",
    match_points: points,
    wins,
    losses,
    byes: 0,
    omw_pct: omw,
    oomw_pct: 50,
  };
}

function session(
  me: ParticipantView,
  currentMatch: MatchView | null,
  bye: boolean,
  roundNumber: number,
): ParticipantSessionView {
  return {
    participant: me,
    session_expires_at: NOW + 43_200_000,
    current_round: { id: `r-${roundNumber}`, number: roundNumber, stage: "SWISS" },
    current_match: currentMatch,
    bye,
  };
}

function envelope(
  tournament: TournamentView,
  participants: ParticipantView[],
  rounds: RoundView[],
  standings: StandingRow[],
  me: ParticipantSessionView | null,
): SnapshotEnvelope {
  const snapshot: TournamentSnapshot = {
    tournament,
    participants,
    rounds,
    standings,
    server_time: NOW,
  };
  return {
    tournament_id: tournament.id,
    revision: tournament.revision,
    snapshot,
    me,
  };
}

/* ---------------- join-disclosure ---------------- */

function joinDisclosureEnvelope(): SnapshotEnvelope {
  const tournament = baseTournament({
    id: "t-join",
    state: "LOBBY",
    registration_open: true,
    current_round: 0,
    revision: 5,
  });
  const participants = [
    participant("p-maya", "Maya", 1),
    participant("p-sam", "Sam", 2),
    participant("p-rin", "Rin", 3),
    participant("p-diego", "Diego", 4),
    participant("p-ada", "Ada", 5),
    participant("p-kofi", "Kofi", 6),
  ];
  return envelope(tournament, participants, [], [], null);
}

/* ---------------- live-match-confirm ---------------- */

function liveMatchEnvelope(): SnapshotEnvelope {
  const maya = participant("p-maya", "Maya", 1);
  const sam = participant("p-sam", "Sam", 2);
  const rin = participant("p-rin", "Rin", 3);
  const diego = participant("p-diego", "Diego", 4);
  const mine = matchView({
    id: "m-live-1",
    round_id: "r-1",
    round_number: 1,
    table_number: 1,
    status: "PENDING_CONFIRM",
    seats: [
      { slot: 0, participant_id: maya.id },
      { slot: 1, participant_id: sam.id },
    ],
    submission_count: 1,
    my_submission: {
      participant_id: maya.id,
      outcome: "WIN",
      submitted_at: NOW - 30_000,
    },
  });
  const other = matchView({
    id: "m-live-2",
    round_id: "r-1",
    round_number: 1,
    match_index: 1,
    table_number: 2,
    status: "OPEN",
    seats: [
      { slot: 0, participant_id: rin.id },
      { slot: 1, participant_id: diego.id },
    ],
  });
  const tournament = baseTournament({
    id: "t-live",
    state: "IN_PROGRESS",
    current_round: 1,
    revision: 12,
  });
  const rounds = [roundView("r-1", 1, "ACTIVE", [mine, other])];
  const standings = [
    standingRow(maya.id, maya.display_name, 1, 1, 2, 0, 2, 66.7),
    standingRow(sam.id, sam.display_name, 2, 2, 1, 1, 1, 55.6),
    standingRow(rin.id, rin.display_name, 3, 3, 1, 1, 1, 50),
    standingRow(diego.id, diego.display_name, 4, 4, 0, 2, 0, 33.3),
  ];
  return envelope(
    tournament,
    [maya, sam, rin, diego],
    rounds,
    standings,
    session(maya, mine, false, 1),
  );
}

/* ---------------- bye-and-recovery ---------------- */

function byeEnvelope(): SnapshotEnvelope {
  const maya = participant("p-maya", "Maya", 1);
  const sam = participant("p-sam", "Sam", 2);
  const byeMatch = matchView({
    id: "m-bye",
    table_number: null,
    status: "BYE",
    seats: [{ slot: 0, participant_id: maya.id }],
    winner_id: maya.id,
    resolved_by: "BYE",
  });
  const other = matchView({
    id: "m-bye-2",
    match_index: 1,
    table_number: 2,
    seats: [
      { slot: 0, participant_id: sam.id },
      { slot: 1, participant_id: "p-rin" },
    ],
  });
  const tournament = baseTournament({
    id: "t-bye",
    state: "IN_PROGRESS",
    current_round: 2,
    revision: 9,
  });
  const rounds = [roundView("r-2", 2, "ACTIVE", [byeMatch, other])];
  const standings = [
    standingRow(maya.id, maya.display_name, 1, 1, 2, 0, 2, 66.7),
    standingRow(sam.id, sam.display_name, 2, 2, 1, 1, 1, 50),
  ];
  return envelope(
    tournament,
    [maya, sam, participant("p-rin", "Rin", 3)],
    rounds,
    standings,
    session(maya, byeMatch, true, 2),
  );
}

/* ---------------- stories ---------------- */

const meta: Meta<typeof ParticipantPass> = {
  title: "Surfaces/ParticipantPass",
  id: "participant-pass",
  component: ParticipantPass,
  parameters: { layout: "fullscreen" },
};
export default meta;

type Story = StoryObj<typeof meta>;

/** participant-pass--join-disclosure — fresh device, disclosure above the join form. */
export const JoinDisclosure: Story = {
  args: {
    mode: "event",
    tournamentId: "t-join",
    previewSnapshot: joinDisclosureEnvelope(),
    previewConnection: "live",
  },
  render: (args) => (
    <main className="app-shell app-shell--pass">
      <ParticipantPass {...args} />
    </main>
  ),
};

/** participant-pass--live-match-confirm — live Round 1 pairing toast above the
 *  huge Table #1 hero, pending confirmation and cancel-report control. */
export const LiveMatchConfirm: Story = {
  args: {
    mode: "event",
    tournamentId: "t-live",
    previewSnapshot: liveMatchEnvelope(),
    previewConnection: "live",
    previewNotification: {
      roundNumber: 1,
      tableNumber: 1,
      opponentName: "Sam",
    },
  },
  render: (args) => (
    <main className="app-shell app-shell--pass">
      <ParticipantPass {...args} />
    </main>
  ),
};

/** participant-pass--bye-and-recovery — BYE hero plus non-consuming recovery confirm and dead-end states. */
export const ByeAndRecovery: Story = {
  args: {
    mode: "event",
    tournamentId: "t-bye",
    previewSnapshot: byeEnvelope(),
    previewConnection: "live",
  },
  render: (args) => (
    <main className="app-shell app-shell--pass pp-gallery" style={{ padding: "10px 12px" }}>
      <style>{GALLERY_CSS}</style>
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          alignItems: "flex-start",
          justifyContent: "center",
        }}
      >
        <div style={{ flex: "1 1 340px", width: "min(100%, 390px)" }}>
          <ParticipantPass {...args} />
        </div>
        <div style={{ flex: "1 1 340px", width: "min(100%, 390px)" }}>
          <RecoveryPage
            code={RECOVERY_SAMPLE_CODE}
            previewState="confirm"
          />
        </div>
        <div style={{ flex: "1 1 340px", width: "min(100%, 390px)" }}>
          <RecoveryPage
            code={RECOVERY_SAMPLE_CODE}
            previewState="unavailable"
          />
        </div>
      </div>
    </main>
  ),
};
