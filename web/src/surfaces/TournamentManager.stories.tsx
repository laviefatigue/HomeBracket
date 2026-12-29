import type { Meta, StoryObj } from "@storybook/react-vite";
import type {
  AdminSettings,
  ParticipantView,
  PresetView,
  RecoveryView,
  RegularAliasView,
  ServerConfigResponse,
  StandingRow,
  TournamentSnapshot,
  TournamentSummary,
} from "../contracts";
import { buildLocalQrPath } from "../components/LocalQr";
import { TournamentManager, type TournamentManagerPreviewData } from "./TournamentManager";

const NOW = Date.now();
const DAY = 86_400_000;
const HOUR = 3_600_000;
const ORIGIN = typeof window !== "undefined" ? window.location.origin : "";

function summary(
  overrides: Partial<TournamentSummary> & Pick<TournamentSummary, "id" | "name">,
): TournamentSummary {
  return {
    series_tag: null,
    format: "SWISS_TOP_CUT",
    state: "LOBBY",
    registration_open: false,
    round_count: 3,
    top_cut_size: null,
    current_round: 0,
    participant_count: 0,
    revision: 1,
    created_at: NOW - 2 * HOUR,
    started_at: null,
    completed_at: null,
    credential_purged_at: null,
    preset_id: null,
    seed: 0,
    tables_count: 8,
    archived_at: null,
    ...overrides,
  };
}

const NAMES = ["Maya", "Ravi", "Jules", "Nia", "Owen", "Sasha", "Theo", "Priya"];

function player(
  id: string,
  display_name: string,
  seed: number,
  status: ParticipantView["status"] = "ACTIVE",
): ParticipantView {
  return {
    id,
    display_name,
    seed,
    status,
    entry_round: 1,
    joined_at: NOW - 3 * HOUR,
    dropped_at: status === "DROPPED" ? NOW - 20 * 60_000 : null,
  };
}

const LIVE_ONE = summary({
  id: "0190f3a0-0000-7000-8000-000000000001",
  name: "Friday Night Swiss",
  series_tag: "Friday",
  state: "IN_PROGRESS",
  registration_open: true,
  round_count: 3,
  top_cut_size: 4,
  current_round: 2,
  participant_count: 8,
  revision: 17,
  started_at: NOW - 2 * HOUR,
  created_at: NOW - 5 * HOUR,
});

const LIVE_TWO = summary({
  id: "0190f3a0-0000-7000-8000-000000000002",
  name: "Wednesday Commander",
  series_tag: "Weekly",
  state: "LOBBY",
  registration_open: true,
  round_count: 4,
  top_cut_size: null,
  participant_count: 5,
  tables_count: 6,
  created_at: NOW - 40 * 60_000,
});

const PAST_ONE = summary({
  id: "0190f3a0-0000-7000-8000-000000000003",
  name: "Summer Showdown",
  series_tag: "Showdown",
  format: "SINGLE_ELIMINATION",
  state: "COMPLETED",
  round_count: 4,
  top_cut_size: null,
  current_round: 4,
  participant_count: 16,
  revision: 42,
  created_at: NOW - 30 * DAY,
  started_at: NOW - 30 * DAY + 2 * HOUR,
  completed_at: NOW - 30 * DAY + 7 * HOUR,
  credential_purged_at: NOW - 30 * DAY + 7 * HOUR,
});

const PAST_TWO = summary({
  id: "0190f3a0-0000-7000-8000-000000000004",
  name: "Friday Night Swiss — June",
  series_tag: "Friday",
  state: "COMPLETED",
  round_count: 3,
  top_cut_size: 4,
  current_round: 5,
  participant_count: 12,
  revision: 31,
  created_at: NOW - 14 * DAY,
  started_at: NOW - 14 * DAY + HOUR,
  completed_at: NOW - 14 * DAY + 5 * HOUR,
  credential_purged_at: NOW - 14 * DAY + 5 * HOUR,
});

const ROSTER: ParticipantView[] = [
  player("p-1", "Maya", 1),
  player("p-2", "Ravi", 2),
  player("p-3", "Jules", 3),
  player("p-4", "Nia", 4),
  player("p-5", "Owen", 5),
  player("p-6", "Sasha", 6),
  player("p-7", "Theo", 7),
  player("p-8", "Priya", 8, "DROPPED"),
];

function liveSnapshot(): TournamentSnapshot {
  return {
    tournament: {
      id: LIVE_ONE.id,
      name: LIVE_ONE.name,
      series_tag: LIVE_ONE.series_tag,
      format: LIVE_ONE.format,
      state: LIVE_ONE.state,
      registration_open: LIVE_ONE.registration_open,
      round_count: LIVE_ONE.round_count,
      top_cut_size: LIVE_ONE.top_cut_size,
      current_round: LIVE_ONE.current_round,
      max_participants: 64,
      revision: LIVE_ONE.revision,
      created_at: LIVE_ONE.created_at,
      started_at: LIVE_ONE.started_at,
      completed_at: null,
      credential_purged_at: null,
    },
    participants: ROSTER,
    rounds: [
      {
        id: "round-1",
        number: 1,
        stage: "SWISS",
        status: "COMPLETED",
        forced_rematch: false,
        created_at: NOW - 3 * HOUR,
        completed_at: NOW - 2 * HOUR,
        matches: [
          [0, 1, 4], [1, 2, 5], [2, 3, 6], [3, 4, 7],
        ].map(([index, a, b]) => ({
          id: `r1-m${index}`,
          round_id: "round-1",
          round_number: 1,
          match_index: index,
          table_number: index + 1,
          status: "CONFIRMED" as const,
          seats: [
            { slot: 0 as const, participant_id: `p-${a}` },
            { slot: 1 as const, participant_id: `p-${b}` },
          ],
          next_match_id: null,
          next_slot: null,
          winner_id: `p-${a}`,
          resolved_by: "DUAL_CONFIRM" as const,
          completed_at: NOW - 2 * HOUR,
          submission_count: 2,
          my_submission: null,
        })),
      },
      {
        id: "round-2",
        number: 2,
        stage: "SWISS",
        status: "ACTIVE",
        forced_rematch: false,
        created_at: NOW - 40 * 60_000,
        completed_at: null,
        matches: [
          {
            id: "match-disputed",
            round_id: "round-2",
            round_number: 2,
            match_index: 0,
            table_number: 1,
            status: "DISPUTED",
            seats: [
              { slot: 0, participant_id: "p-1" },
              { slot: 1, participant_id: "p-2" },
            ],
            next_match_id: null,
            next_slot: null,
            winner_id: null,
            resolved_by: null,
            completed_at: null,
            submission_count: 2,
            my_submission: null,
          },
          {
            id: "match-open",
            round_id: "round-2",
            round_number: 2,
            match_index: 1,
            table_number: 2,
            status: "OPEN",
            seats: [
              { slot: 0, participant_id: "p-3" },
              { slot: 1, participant_id: "p-4" },
            ],
            next_match_id: null,
            next_slot: null,
            winner_id: null,
            resolved_by: null,
            completed_at: null,
            submission_count: 0,
            my_submission: null,
          },
          {
            id: "match-pending",
            round_id: "round-2",
            round_number: 2,
            match_index: 2,
            table_number: 3,
            status: "PENDING_CONFIRM",
            seats: [
              { slot: 0, participant_id: "p-5" },
              { slot: 1, participant_id: "p-6" },
            ],
            next_match_id: null,
            next_slot: null,
            winner_id: null,
            resolved_by: null,
            completed_at: null,
            submission_count: 1,
            my_submission: null,
          },
          {
            id: "match-bye",
            round_id: "round-2",
            round_number: 2,
            match_index: 3,
            table_number: null,
            status: "BYE",
            seats: [{ slot: 0, participant_id: "p-7" }],
            next_match_id: null,
            next_slot: null,
            winner_id: "p-7",
            resolved_by: "BYE",
            completed_at: NOW - 25 * 60_000,
            submission_count: 0,
            my_submission: null,
          },
        ],
      },
    ],
    standings: ROSTER.map((entry, index) => ({
      rank: index + 1,
      participant_id: entry.id,
      display_name: entry.display_name,
      seed: entry.seed,
      status: entry.status,
      match_points: Math.max(0, 5 - index),
      wins: Math.max(0, 2 - Math.floor(index / 3)),
      losses: Math.min(2, Math.floor(index / 3)),
      byes: index === 4 ? 1 : 0,
      omw_pct: Math.max(1 / 3, 0.66 - index * 0.04),
      oomw_pct: Math.max(1 / 3, 0.6 - index * 0.03),
    })) as StandingRow[],
    server_time: NOW,
  };
}

const PRESETS: PresetView[] = [
  {
    id: "preset-friday-swiss",
    name: "Friday Swiss Classic",
    format: "SWISS_TOP_CUT",
    swiss_rounds: 3,
    top_cut_size: 4,
    tables_count: 8,
    series_tag: "Friday",
    created_at: NOW - 60 * DAY,
    updated_at: NOW - 10 * DAY,
  },
  {
    id: "preset-sunday-elim",
    name: "Sunday Single Elim",
    format: "SINGLE_ELIMINATION",
    swiss_rounds: null,
    top_cut_size: null,
    tables_count: 8,
    series_tag: "Showdown",
    created_at: NOW - 45 * DAY,
    updated_at: NOW - 5 * DAY,
  },
  {
    id: "preset-weekly-casual",
    name: "Weekly Casual Swiss",
    format: "SWISS_TOP_CUT",
    swiss_rounds: 4,
    top_cut_size: null,
    tables_count: 6,
    series_tag: "Weekly",
    created_at: NOW - 20 * DAY,
    updated_at: NOW - 2 * DAY,
  },
];

const REGULARS: RegularAliasView[] = [
  { id: "alias-maya", display_alias: "Maya", first_seen_at: NOW - 120 * DAY, last_seen_at: NOW - 2 * DAY, attendance_count: 9, merged_into_id: null, anonymized_at: null },
  { id: "alias-ravi", display_alias: "Ravi", first_seen_at: NOW - 90 * DAY, last_seen_at: NOW - 9 * DAY, attendance_count: 6, merged_into_id: null, anonymized_at: null },
  { id: "alias-jules", display_alias: "Jules", first_seen_at: NOW - 70 * DAY, last_seen_at: NOW - 16 * DAY, attendance_count: 4, merged_into_id: null, anonymized_at: null },
  { id: "alias-nia", display_alias: "Nia", first_seen_at: NOW - 50 * DAY, last_seen_at: NOW - 40 * DAY, attendance_count: 3, merged_into_id: null, anonymized_at: null },
  { id: "alias-owen", display_alias: "Owen", first_seen_at: NOW - 30 * DAY, last_seen_at: NOW - 70 * DAY, attendance_count: 1, merged_into_id: null, anonymized_at: null },
];

const SETTINGS: AdminSettings = {
  regulars_retention_days: 90,
  tournament_retention_days: 365,
  controller_display_name: "Front Desk",
  anon_counter: 0,
  tv_pinned_tournament_id: LIVE_ONE.id,
};

const CONFIG: ServerConfigResponse = {
  api_version: 1,
  public_url: ORIGIN,
  lan_url: ORIGIN,
  join_url: ORIGIN + "/join",
  tv_url: ORIGIN + "/tv",
  admin_url: ORIGIN + "/admin",
  controller_display_name: "Front Desk",
  limits: {
    max_participants_default: 64,
    max_participants_hard: 256,
    max_display_name_graphemes: 24,
    max_tournament_name_graphemes: 48,
    max_series_tag_graphemes: 24,
    max_preset_name_graphemes: 32,
    session_ttl_seconds: 43200,
    recovery_ttl_seconds: 300,
    sse_global_max: 256,
    sse_per_tournament_max: 128,
    sse_per_session_max: 2,
  },
  formats: ["SWISS_TOP_CUT", "SINGLE_ELIMINATION"],
  export_version: "1.0",
};

function recovery(participantName: string, code: string): RecoveryView {
  return {
    id: "recovery-" + participantName,
    url: "/r/" + code,
    svg:
      '<svg viewBox="0 0 29 29" width="290" height="290" role="presentation" shape-rendering="crispEdges">' +
      '<rect width="29" height="29" fill="#fffaf0"/>' +
      '<path d="' +
      buildLocalQrPath(participantName + code) +
      '" fill="#14121d"/></svg>',
    expires_at: NOW + 300_000,
  };
}

const basePreview: TournamentManagerPreviewData = {
  authenticated: true,
  tournaments: [LIVE_ONE, LIVE_TWO, PAST_ONE, PAST_TWO],
  presets: PRESETS,
  regulars: REGULARS,
  settings: SETTINGS,
  config: CONFIG,
  selectedTournamentId: LIVE_ONE.id,
  snapshot: liveSnapshot(),
};

const dashboardPreview: TournamentManagerPreviewData = {
  ...basePreview,
  initialView: "players",
  initialRecovery: {
    recovery: recovery("Maya", "MayaCounterQr0123456789AbCdEfGh"),
    participantName: "Maya",
    participantId: "p-1",
  },
};

const regularsPreview: TournamentManagerPreviewData = {
  ...basePreview,
  initialView: "regulars",
};

const meta: Meta<typeof TournamentManager> = {
  title: "Surfaces/TournamentManager",
  id: "tournament-manager",
  component: TournamentManager,
  parameters: { layout: "fullscreen" },
};

export default meta;
type Story = StoryObj<typeof TournamentManager>;

/** tournament-manager--dashboard-and-ops — full-viewport AppWorkspace on the
 *  Players tab with the 5-minute Recovery QR modal over the backdrop. */
export const DashboardAndOps: Story = {
  name: "Dashboard & Ops",
  args: { previewData: dashboardPreview },
};

/** tournament-manager--regulars-and-presets — full-viewport AppWorkspace on
 *  Regulars: compact retention control in the header, crisp table, no overflow. */
export const RegularsAndPresets: Story = {
  name: "Regulars & Presets",
  args: { previewData: regularsPreview },
};
