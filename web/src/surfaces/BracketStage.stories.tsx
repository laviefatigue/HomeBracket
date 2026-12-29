import type { Meta, StoryObj } from "@storybook/react-vite";
import { BracketStage } from "./BracketStage";
import { AppWorkspace, type WorkspacePreviewData } from "./AppWorkspace";
import type {
  MatchStatus,
  MatchView,
  ParticipantView,
  ResultSource,
  RoundStage,
  RoundStatus,
  RoundView,
  StandingRow,
  TournamentFormat,
  TournamentSnapshot,
  TournamentState,
  TournamentSummary,
  TournamentView,
} from "../contracts";

/**
 * Canon bracket-stage stories (v2 unified app).
 * Story IDs:
 *   bracket-stage--lobby-check-in
 *   bracket-stage--swiss-live
 *   bracket-stage--single-elim-live
 *   bracket-stage--pending-and-disputed
 */

const NAMES = ["Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June", "Pax"];

/* ---------------- DTO fixture builders ---------------- */

function participant(seed: number): ParticipantView {
  return {
    id: `p-${seed}`,
    display_name: NAMES[seed - 1] ?? `Player ${seed}`,
    seed,
    status: "ACTIVE",
    entry_round: 1,
    joined_at: 1_700_000_000_000,
    dropped_at: null,
  };
}

interface MatchOptions {
  status?: MatchStatus;
  table?: number | null;
  seats?: Array<[number, (0 | 1)?]>;
  next?: { matchId: string; slot: 0 | 1 } | null;
  winnerSeed?: number | null;
  resolvedBy?: ResultSource | null;
  submissions?: number;
}

function match(
  id: string,
  roundId: string,
  roundNumber: number,
  matchIndex: number,
  options: MatchOptions = {},
): MatchView {
  const status = options.status ?? "OPEN";
  const seatPairs = options.seats ?? [];
  const unpaired = status === "SCHEDULED" && seatPairs.length === 0;
  return {
    id,
    round_id: roundId,
    round_number: roundNumber,
    match_index: matchIndex,
    table_number: options.table ?? (status === "BYE" || unpaired ? null : matchIndex + 1),
    status,
    seats: seatPairs.map((pair) => ({ slot: pair[1] ?? 0, participant_id: `p-${pair[0]}` })),
    next_match_id: options.next ? options.next.matchId : null,
    next_slot: options.next ? options.next.slot : null,
    winner_id: options.winnerSeed ? `p-${options.winnerSeed}` : null,
    resolved_by: options.resolvedBy ?? null,
    completed_at: status === "CONFIRMED" || status === "BYE" ? 1_700_000_000_500 : null,
    submission_count:
      options.submissions ?? (status === "CONFIRMED" ? 2 : status === "PENDING_CONFIRM" ? 1 : 0),
    my_submission: null,
  };
}

function round(
  id: string,
  number: number,
  stage: RoundStage,
  status: RoundStatus,
  matches: MatchView[],
): RoundView {
  return {
    id,
    number,
    stage,
    status,
    forced_rematch: false,
    created_at: 1_700_000_000_000,
    completed_at: status === "COMPLETED" ? 1_700_000_000_400 : null,
    matches,
  };
}

function standings(
  entries: Array<{ seed: number; wins: number; losses: number; byes?: number }>,
): StandingRow[] {
  return entries.map((entry, index) => ({
    rank: index + 1,
    participant_id: `p-${entry.seed}`,
    display_name: NAMES[entry.seed - 1] ?? `Player ${entry.seed}`,
    seed: entry.seed,
    status: "ACTIVE",
    match_points: entry.wins + (entry.byes ?? 0),
    wins: entry.wins,
    losses: entry.losses,
    byes: entry.byes ?? 0,
    omw_pct: Math.max(1 / 3, 0.4 + index * 0.03),
    oomw_pct: Math.max(1 / 3, 0.45 + index * 0.02),
  }));
}

function snapshot(config: {
  id: string;
  name: string;
  seriesTag: string | null;
  format: TournamentFormat;
  state: TournamentState;
  roundCount: number;
  currentRound: number;
  topCutSize: number | null;
  revision: number;
  rounds: RoundView[];
  standings: StandingRow[];
  participants?: ParticipantView[];
}): TournamentSnapshot {
  const tournament: TournamentView = {
    id: config.id,
    name: config.name,
    series_tag: config.seriesTag,
    format: config.format,
    state: config.state,
    registration_open: config.state === "LOBBY",
    round_count: config.roundCount,
    top_cut_size: config.topCutSize,
    current_round: config.currentRound,
    max_participants: 16,
    revision: config.revision,
    created_at: 1_700_000_000_000,
    started_at: config.state === "LOBBY" ? null : 1_700_000_000_100,
    completed_at: config.state === "COMPLETED" ? 1_700_000_010_000 : null,
    credential_purged_at: null,
  };
  return {
    tournament,
    participants: config.participants ?? NAMES.map((_, index) => participant(index + 1)),
    rounds: config.rounds,
    standings: config.standings,
    server_time: 1_700_000_020_000,
  };
}

function summaryFromSnapshot(sc: TournamentSnapshot): TournamentSummary {
  return {
    ...sc.tournament,
    participant_count: sc.participants.length,
    preset_id: null,
    seed: 0,
    tables_count: 8,
    archived_at: null,
  };
}

/* ---------------- Canon fixtures ---------------- */

function lobbySnapshot(): TournamentSnapshot {
  return snapshot({
    id: "t-lobby",
    name: "Friday Night Swiss",
    seriesTag: "FRIDAY",
    format: "SWISS_TOP_CUT",
    state: "LOBBY",
    roundCount: 4,
    currentRound: 0,
    topCutSize: 4,
    revision: 3,
    rounds: [],
    standings: [],
    participants: NAMES.slice(0, 5).map((_, index) => participant(index + 1)),
  });
}

function swissLiveSnapshot(): TournamentSnapshot {
  return snapshot({
    id: "t-swiss",
    name: "Tuesday Smash",
    seriesTag: "TUESDAY",
    format: "SWISS_TOP_CUT",
    state: "IN_PROGRESS",
    roundCount: 5,
    currentRound: 2,
    topCutSize: 4,
    revision: 42,
    rounds: [
      round("swiss-1", 1, "SWISS", "COMPLETED", [
        match("sw1-0", "swiss-1", 1, 0, { status: "CONFIRMED", seats: [[1, 0], [5, 1]], winnerSeed: 1, resolvedBy: "DUAL_CONFIRM" }),
        match("sw1-1", "swiss-1", 1, 1, { status: "CONFIRMED", seats: [[2, 0], [6, 1]], winnerSeed: 6, resolvedBy: "DUAL_CONFIRM" }),
        match("sw1-2", "swiss-1", 1, 2, { status: "CONFIRMED", seats: [[3, 0], [7, 1]], winnerSeed: 3, resolvedBy: "DUAL_CONFIRM" }),
        match("sw1-3", "swiss-1", 1, 3, { status: "CONFIRMED", seats: [[4, 0], [8, 1]], winnerSeed: 8, resolvedBy: "DUAL_CONFIRM" }),
      ]),
      round("swiss-2", 2, "SWISS", "ACTIVE", [
        match("sw2-0", "swiss-2", 2, 0, { status: "CONFIRMED", seats: [[1, 0], [6, 1]], winnerSeed: 1, resolvedBy: "DUAL_CONFIRM" }),
        match("sw2-1", "swiss-2", 2, 1, { status: "PENDING_CONFIRM", seats: [[3, 0], [8, 1]], submissions: 1 }),
        match("sw2-2", "swiss-2", 2, 2, { status: "OPEN", seats: [[2, 0], [5, 1]] }),
        match("sw2-3", "swiss-2", 2, 3, { status: "OPEN", seats: [[4, 0], [7, 1]] }),
      ]),
    ],
    standings: standings([
      { seed: 1, wins: 2, losses: 0 },
      { seed: 3, wins: 2, losses: 0 },
      { seed: 6, wins: 1, losses: 1 },
      { seed: 8, wins: 1, losses: 1 },
      { seed: 2, wins: 1, losses: 1 },
      { seed: 5, wins: 1, losses: 1 },
      { seed: 4, wins: 0, losses: 2 },
      { seed: 7, wins: 0, losses: 2 },
    ]),
  });
}

function singleElimSnapshot(): TournamentSnapshot {
  return snapshot({
    id: "t-single-elim",
    name: "Friday Knockout",
    seriesTag: null,
    format: "SINGLE_ELIMINATION",
    state: "IN_PROGRESS",
    roundCount: 3,
    currentRound: 1,
    topCutSize: null,
    revision: 15,
    rounds: [
      round("qf", 1, "ELIMINATION", "ACTIVE", [
        match("qf-0", "qf", 1, 0, { status: "OPEN", seats: [[1, 0], [8, 1]], next: { matchId: "sf-0", slot: 0 } }),
        match("qf-1", "qf", 1, 1, { status: "BYE", seats: [[4]], winnerSeed: 4, resolvedBy: "BYE", next: { matchId: "sf-0", slot: 1 } }),
        match("qf-2", "qf", 1, 2, { status: "OPEN", seats: [[2, 0], [7, 1]], next: { matchId: "sf-1", slot: 0 } }),
        match("qf-3", "qf", 1, 3, { status: "OPEN", seats: [[3, 0], [6, 1]], next: { matchId: "sf-1", slot: 1 } }),
      ]),
      round("sf", 2, "ELIMINATION", "SCHEDULED", [
        match("sf-0", "sf", 2, 0, { status: "SCHEDULED", seats: [], next: { matchId: "final-0", slot: 0 } }),
        match("sf-1", "sf", 2, 1, { status: "SCHEDULED", seats: [], next: { matchId: "final-0", slot: 1 } }),
      ]),
      round("final", 3, "ELIMINATION", "SCHEDULED", [
        match("final-0", "final", 3, 0, { status: "SCHEDULED", seats: [] }),
      ]),
    ],
    standings: standings([
      { seed: 4, wins: 1, losses: 0, byes: 1 },
      { seed: 1, wins: 0, losses: 0 },
      { seed: 2, wins: 0, losses: 0 },
      { seed: 3, wins: 0, losses: 0 },
      { seed: 5, wins: 0, losses: 0 },
      { seed: 6, wins: 0, losses: 0 },
      { seed: 7, wins: 0, losses: 0 },
      { seed: 8, wins: 0, losses: 0 },
    ]),
  });
}

function singleElimCompletedSnapshot(): TournamentSnapshot {
  const base = singleElimSnapshot();
  const completedRounds = base.rounds.map((r) => ({
    ...r,
    status: "COMPLETED" as const,
    matches: r.matches.map((m) => {
      if (r.number === 3) {
        return {
          ...m,
          table_number: 1,
          status: "CONFIRMED" as const,
          seats: [
            { slot: 0 as const, participant_id: "p-1" },
            { slot: 1 as const, participant_id: "p-2" },
          ],
          winner_id: "p-1",
          resolved_by: "DUAL_CONFIRM" as const,
          submission_count: 2,
        };
      }
      if (r.number === 2) {
        return {
          ...m,
          table_number: m.match_index + 1,
          status: "CONFIRMED" as const,
          seats:
            m.match_index === 0
              ? [
                  { slot: 0 as const, participant_id: "p-1" },
                  { slot: 1 as const, participant_id: "p-4" },
                ]
              : [
                  { slot: 0 as const, participant_id: "p-2" },
                  { slot: 1 as const, participant_id: "p-3" },
                ],
          winner_id: m.match_index === 0 ? "p-1" : "p-2",
          resolved_by: "DUAL_CONFIRM" as const,
          submission_count: 2,
        };
      }
      if (m.status === "BYE") return m;
      const winnerByIndex = ["p-1", "p-4", "p-2", "p-3"][m.match_index] ?? "p-1";
      return {
        ...m,
        status: "CONFIRMED" as const,
        winner_id: winnerByIndex,
        resolved_by: "DUAL_CONFIRM" as const,
        submission_count: 2,
      };
    }),
  }));
  return {
    ...base,
    tournament: {
      ...base.tournament,
      state: "COMPLETED",
      current_round: 3,
      completed_at: 1_700_000_010_000,
    },
    rounds: completedRounds,
    standings: standings([
      { seed: 1, wins: 3, losses: 0 },
      { seed: 2, wins: 2, losses: 1 },
      { seed: 4, wins: 2, losses: 1, byes: 1 },
      { seed: 3, wins: 1, losses: 2 },
      { seed: 6, wins: 1, losses: 1 },
      { seed: 8, wins: 1, losses: 1 },
      { seed: 5, wins: 0, losses: 2 },
      { seed: 7, wins: 0, losses: 2 },
    ]),
  };
}

function pendingAndDisputedSnapshot(): TournamentSnapshot {
  return snapshot({
    id: "t-mixed",
    name: "Proof Night",
    seriesTag: null,
    format: "SWISS_TOP_CUT",
    state: "IN_PROGRESS",
    roundCount: 5,
    currentRound: 2,
    topCutSize: 4,
    revision: 63,
    rounds: [
      round("mixed-r2", 2, "SWISS", "ACTIVE", [
        match("mx-0", "mixed-r2", 2, 0, { status: "SCHEDULED", seats: [] }),
        match("mx-1", "mixed-r2", 2, 1, { status: "OPEN", seats: [[3, 0], [4, 1]] }),
        match("mx-2", "mixed-r2", 2, 2, { status: "PENDING_CONFIRM", seats: [[5, 0], [6, 1]], submissions: 1 }),
        match("mx-3", "mixed-r2", 2, 3, { status: "DISPUTED", seats: [[7, 0], [8, 1]], submissions: 2 }),
        match("mx-4", "mixed-r2", 2, 4, { status: "CONFIRMED", seats: [[1, 0], [2, 1]], winnerSeed: 1, resolvedBy: "DUAL_CONFIRM" }),
        match("mx-5", "mixed-r2", 2, 5, { status: "BYE", seats: [[4]], winnerSeed: 4, resolvedBy: "BYE" }),
      ]),
    ],
    standings: standings([
      { seed: 1, wins: 1, losses: 0 },
      { seed: 4, wins: 1, losses: 0, byes: 1 },
      { seed: 5, wins: 0, losses: 0 },
      { seed: 6, wins: 0, losses: 0 },
      { seed: 7, wins: 0, losses: 0 },
      { seed: 8, wins: 0, losses: 0 },
      { seed: 2, wins: 0, losses: 1 },
      { seed: 3, wins: 0, losses: 0 },
    ]),
  });
}

function workspacePreview(
  sc: TournamentSnapshot,
  extra: Partial<WorkspacePreviewData> = {},
): WorkspacePreviewData {
  return {
    authenticated: true,
    tournaments: [summaryFromSnapshot(sc)],
    selectedTournamentId: sc.tournament.id,
    snapshot: sc,
    initialView: "bracket",
    ...extra,
  };
}

/* ---------------- Stories ---------------- */

const noop = () => undefined;

const meta: Meta<typeof BracketStage> = {
  title: "Surfaces/BracketStage",
  id: "bracket-stage",
  component: BracketStage,
  parameters: { layout: "fullscreen" },
};
export default meta;

type Story = StoryObj<typeof meta>;

/** bracket-stage--lobby-check-in — full-bleed Registering Lobby: giant Join QR,
 *  five players popping in live, and the golden Shuffle & Start Round 1 CTA. */
export const LobbyCheckIn: Story = {
  name: "Lobby Check-In",
  args: {
    mode: "stage",
    tournamentId: "t-lobby",
    previewSnapshot: lobbySnapshot(),
    hideChrome: true,
    organizer: true,
    previewJoinUrl:
      typeof window !== "undefined" && window.location.origin
        ? `${window.location.origin}/t/t-lobby/join`
        : "/t/t-lobby/join",
    onStartRound: noop,
    onCounterAdd: noop,
    onRenameParticipant: noop,
    onRecoverParticipant: noop,
    onDropParticipant: noop,
  },
};

/** bracket-stage--swiss-live — full-viewport AppWorkspace with the event rail
 *  and a two-round Swiss bracket filling the screen cleanly (zero clipping). */
export const SwissLive: Story = {
  name: "Swiss Live (AppWorkspace)",
  args: {},
  render: () => <AppWorkspace previewData={workspacePreview(swissLiveSnapshot())} />,
};

/** bracket-stage--single-elim-live — pure Present/TV display mode: full-bleed
 *  8-player tree with orthogonal SVG connectors and the champion throne slot. */
export const SingleElimLive: Story = {
  name: "Single Elim Live (TV Display)",
  args: {
    mode: "tv",
    tournamentId: "t-single-elim",
    previewSnapshot: singleElimSnapshot(),
    hideChrome: true,
  },
};

/** Hidden proof story: COMPLETED state — gold CHAMPION banner, THRONE plaque,
 *  Run Again / Export CSV and the Past section in the rail. */
export const ChampionComplete: Story = {
  name: "Champion (proof)",
  tags: ["!dev"],
  args: {},
  render: () => (
    <AppWorkspace previewData={workspacePreview(singleElimCompletedSnapshot())} />
  ),
};

/** bracket-stage--pending-and-disputed — full-viewport AppWorkspace with every
 *  card state at 0px drift and the right Match Inspector open on the dispute. */
export const PendingAndDisputed: Story = {
  name: "Pending & Disputed (Inspector)",
  args: {},
  render: () => (
    <AppWorkspace
      previewData={workspacePreview(pendingAndDisputedSnapshot(), {
        initialInspectorMatchId: "mx-3",
      })}
    />
  ),
};
