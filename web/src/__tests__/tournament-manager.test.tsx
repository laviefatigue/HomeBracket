import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import {
  TournamentManager,
  type TournamentManagerPreviewData,
} from "../surfaces/TournamentManager";
import type {
  AdminSettings,
  AdminSnapshotEnvelope,
  AuditEventView,
  MatchView,
  ParticipantView,
  PresetView,
  RecoveryView,
  RegularAliasView,
  RoundView,
  ServerConfigResponse,
  TournamentFormat,
  TournamentSnapshot,
  TournamentSummary,
  TournamentView,
} from "../contracts";

const BASE = Date.now();
const DAY = 86_400_000;
const HOUR = 3_600_000;
const ORIGIN = window.location.origin;

/* ------------------------------------------------------------------ */
/* Fixtures (real DTO shapes)                                          */
/* ------------------------------------------------------------------ */

function makeSummary(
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
    created_at: BASE - 2 * HOUR,
    started_at: null,
    completed_at: null,
    credential_purged_at: null,
    preset_id: null,
    seed: 0,
    tables_count: null,
    archived_at: null,
    ...overrides,
  };
}

function toView(tournament: TournamentSummary): TournamentView {
  return {
    id: tournament.id,
    name: tournament.name,
    series_tag: tournament.series_tag,
    format: tournament.format,
    state: tournament.state,
    registration_open: tournament.registration_open,
    round_count: tournament.round_count,
    top_cut_size: tournament.top_cut_size,
    current_round: tournament.current_round,
    max_participants: 64,
    revision: tournament.revision,
    created_at: tournament.created_at,
    started_at: tournament.started_at,
    completed_at: tournament.completed_at,
    credential_purged_at: tournament.credential_purged_at,
  };
}

function makeParticipant(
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
    joined_at: BASE - 3 * HOUR,
    dropped_at: status === "DROPPED" ? BASE - 20 * 60_000 : null,
  };
}

function makeMatch(
  overrides: Partial<MatchView> & Pick<MatchView, "id" | "status" | "seats">,
): MatchView {
  return {
    round_id: "r-2",
    round_number: 2,
    match_index: 0,
    table_number: null,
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

function makeAlias(
  id: string,
  displayAlias: string,
  attendanceCount: number,
  lastSeenDaysAgo: number,
): RegularAliasView {
  return {
    id,
    display_alias: displayAlias,
    first_seen_at: BASE - (lastSeenDaysAgo + 30) * DAY,
    last_seen_at: BASE - lastSeenDaysAgo * DAY,
    attendance_count: attendanceCount,
    merged_into_id: null,
    anonymized_at: null,
  };
}

function makeRecovery(participantId: string): RecoveryView {
  return {
    id: "rec-" + participantId + "-" + Date.now(),
    url: "/r/AbCdEfGhIjKlMnOpQrStUvWxYz012345",
    svg:
      '<svg viewBox="0 0 21 21" width="210" height="210"><rect width="21" height="21" fill="#fffaf0"/><rect x="1" y="1" width="19" height="19" fill="#14121d"/></svg>',
    expires_at: Date.now() + 300_000,
  };
}

function seedData() {
  const live = makeSummary({
    id: "t-live",
    name: "Friday Night Swiss",
    series_tag: "Friday",
    state: "IN_PROGRESS",
    round_count: 3,
    top_cut_size: 4,
    current_round: 2,
    participant_count: 8,
    revision: 12,
    tables_count: 8,
    started_at: BASE - 2 * HOUR,
  });
  const lobby = makeSummary({
    id: "t-lobby",
    name: "Wednesday Commander",
    series_tag: "Weekly",
    state: "LOBBY",
    registration_open: true,
    round_count: 4,
    top_cut_size: null,
    participant_count: 5,
    tables_count: 6,
  });
  const past = makeSummary({
    id: "t-past",
    name: "Summer Showdown",
    series_tag: "Showdown",
    format: "SINGLE_ELIMINATION",
    state: "COMPLETED",
    round_count: 4,
    current_round: 4,
    participant_count: 16,
    revision: 42,
    created_at: BASE - 30 * DAY,
    started_at: BASE - 30 * DAY + 2 * HOUR,
    completed_at: BASE - 30 * DAY + 7 * HOUR,
    credential_purged_at: BASE - 30 * DAY + 7 * HOUR,
  });
  const tournaments = [live, lobby, past];

  const participants: ParticipantView[] = [
    makeParticipant("p-1", "Maya", 1),
    makeParticipant("p-2", "Ravi", 2),
    makeParticipant("p-3", "Jules", 3),
    makeParticipant("p-4", "Nia", 4),
    makeParticipant("p-5", "Owen", 5),
    makeParticipant("p-6", "Sasha", 6),
    makeParticipant("p-7", "Theo", 7),
    makeParticipant("p-8", "Priya", 8, "DROPPED"),
  ];

  const matches: MatchView[] = [
    makeMatch({
      id: "m-disputed",
      match_index: 0,
      table_number: 1,
      status: "DISPUTED",
      seats: [
        { slot: 0, participant_id: "p-1" },
        { slot: 1, participant_id: "p-2" },
      ],
      submission_count: 2,
    }),
    makeMatch({
      id: "m-open",
      match_index: 1,
      table_number: 2,
      status: "OPEN",
      seats: [
        { slot: 0, participant_id: "p-3" },
        { slot: 1, participant_id: "p-4" },
      ],
    }),
    makeMatch({
      id: "m-bye",
      match_index: 2,
      status: "BYE",
      seats: [{ slot: 0, participant_id: "p-5" }],
      winner_id: "p-5",
      resolved_by: "BYE",
      completed_at: BASE - 25 * 60_000,
    }),
    makeMatch({
      id: "m-pending",
      match_index: 3,
      table_number: 3,
      status: "PENDING_CONFIRM",
      seats: [
        { slot: 0, participant_id: "p-6" },
        { slot: 1, participant_id: "p-7" },
      ],
      submission_count: 1,
    }),
  ];

  const round: RoundView = {
    id: "r-2",
    number: 2,
    stage: "SWISS",
    status: "ACTIVE",
    forced_rematch: false,
    created_at: BASE - 40 * 60_000,
    completed_at: null,
    matches,
  };

  const snapshot: TournamentSnapshot = {
    tournament: toView(live),
    participants,
    rounds: [round],
    standings: [],
    server_time: BASE,
  };

  const envelope: AdminSnapshotEnvelope = {
    tournament_id: live.id,
    revision: live.revision,
    snapshot,
    submissions_by_match: {
      "m-disputed": [
        { participant_id: "p-1", outcome: "WIN", submitted_at: BASE - 12 * 60_000 },
        { participant_id: "p-2", outcome: "LOSS", submitted_at: BASE - 10 * 60_000 },
      ],
      "m-pending": [
        { participant_id: "p-6", outcome: "WIN", submitted_at: BASE - 4 * 60_000 },
      ],
      "m-open": [],
      "m-bye": [],
    },
    active_participant_sessions: 7,
    active_recovery_tokens: 0,
  };

  const regulars: RegularAliasView[] = [
    makeAlias("a-maya", "Maya", 9, 2),
    makeAlias("a-ravi", "Ravi", 6, 9),
    makeAlias("a-jules", "Jules", 4, 16),
    makeAlias("a-nia", "Nia", 3, 40),
    makeAlias("a-owen", "Owen", 1, 70),
  ];

  const presets: PresetView[] = [
    {
      id: "preset-friday",
      name: "Friday Swiss Classic",
      format: "SWISS_TOP_CUT",
      swiss_rounds: 3,
      top_cut_size: 4,
      tables_count: 8,
      series_tag: "Friday",
      created_at: BASE - 60 * DAY,
      updated_at: BASE - 10 * DAY,
    },
  ];

  const settings: AdminSettings = {
    regulars_retention_days: 90,
    tournament_retention_days: 365,
    controller_display_name: "Front Desk",
    anon_counter: 0,
    tv_pinned_tournament_id: null,
  };

  const config: ServerConfigResponse = {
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

  const audits: Record<string, AuditEventView[]> = {
    "t-live": [
      {
        id: 1,
        tournament_id: "t-live",
        occurred_at: BASE - 600_000,
        actor_type: "ORGANIZER",
        action: "MATCH_OVERRIDE",
        target_kind: "match",
        target_id: "m-disputed",
        reason: "Both players agreed Ravi won",
        detail: {
          match_id: "m-disputed",
          winner_id: "p-2",
          token: "supersecret-token-value",
          participant_name: "Maya",
        },
      },
      {
        id: 2,
        tournament_id: "t-live",
        occurred_at: BASE - 300_000,
        actor_type: "SYSTEM",
        action: "ROUND_FORCED_REMATCH",
        target_kind: "round",
        target_id: "r-2",
        reason: null,
        detail: { round_number: 2 },
      },
      {
        id: 3,
        tournament_id: "t-other",
        occurred_at: BASE - 100_000,
        actor_type: "SYSTEM",
        action: "OTHER_TOURNAMENT_EVENT",
        target_kind: null,
        target_id: null,
        reason: null,
        detail: null,
      },
    ],
  };

  const lobbyParticipants: ParticipantView[] = [
    makeParticipant("p-l1", "Ada", 1),
    makeParticipant("p-l2", "Bo", 2),
  ];
  const lobbySnapshot: TournamentSnapshot = {
    tournament: toView(lobby),
    participants: lobbyParticipants,
    rounds: [],
    standings: [],
    server_time: BASE,
  };
  const lobbyEnvelope: AdminSnapshotEnvelope = {
    tournament_id: lobby.id,
    revision: lobby.revision,
    snapshot: lobbySnapshot,
    submissions_by_match: {},
    active_participant_sessions: 2,
    active_recovery_tokens: 0,
  };

  return {
    tournaments,
    participants,
    matches,
    snapshot,
    envelopes: {
      "t-live": envelope,
      "t-lobby": lobbyEnvelope,
    } as Record<string, AdminSnapshotEnvelope>,
    regulars,
    presets,
    settings,
    config,
    audits,
  };
}

/* ------------------------------------------------------------------ */
/* Cookie-only fetch mock for the real api.ts client                   */
/* ------------------------------------------------------------------ */

interface Call {
  method: string;
  url: string;
  body: Record<string, unknown>;
}

function jsonResponse(status: number, payload?: unknown): Response {
  const text = payload === undefined ? "" : JSON.stringify(payload);
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => text,
    blob: async () => new Blob([text], { type: "application/json" }),
  } as unknown as Response;
}

function errorBody(code: string, message: string): { error: { code: string; message: string } } {
  return { error: { code, message } };
}

interface BackendOptions {
  authenticated?: boolean;
  validPasscode?: string;
  rateLimitLogin?: boolean;
}

function createBackend(options: BackendOptions = {}) {
  const seed = seedData();
  const state = {
    authenticated: options.authenticated ?? true,
    validPasscode: options.validPasscode ?? "letmein123",
    rateLimitLogin: options.rateLimitLogin ?? false,
    tournaments: seed.tournaments,
    presets: seed.presets,
    regulars: seed.regulars,
    settings: seed.settings,
    config: seed.config,
    envelopes: new Map<string, AdminSnapshotEnvelope>(Object.entries(seed.envelopes)),
    audits: new Map<string, AuditEventView[]>(Object.entries(seed.audits)),
    calls: [] as Call[],
    counters: { tournament: 0, participant: 0, preset: 0, anon: 0 },
    lastRecovery: null as RecoveryView | null,
  };

  function envelopeFor(id: string): AdminSnapshotEnvelope | undefined {
    const existing = state.envelopes.get(id);
    if (existing) return existing;
    const tournament = state.tournaments.find((item) => item.id === id);
    if (!tournament) return undefined;
    const snapshot: TournamentSnapshot = {
      tournament: toView(tournament),
      participants: [],
      rounds: [],
      standings: [],
      server_time: Date.now(),
    };
    const created: AdminSnapshotEnvelope = {
      tournament_id: id,
      revision: tournament.revision,
      snapshot,
      submissions_by_match: {},
      active_participant_sessions: 0,
      active_recovery_tokens: 0,
    };
    state.envelopes.set(id, created);
    return created;
  }

  function findMatch(envelope: AdminSnapshotEnvelope, matchId: string): MatchView | null {
    for (const round of envelope.snapshot.rounds) {
      for (const match of round.matches) {
        if (match.id === matchId) return match;
      }
    }
    return null;
  }

  function syncTournament(id: string): number {
    const tournament = state.tournaments.find((item) => item.id === id);
    if (!tournament) return 0;
    tournament.revision += 1;
    const envelope = envelopeFor(id);
    if (envelope) {
      envelope.revision = tournament.revision;
      envelope.snapshot.tournament = toView(tournament);
    }
    return tournament.revision;
  }

  function appendAudit(
    tournamentId: string,
    action: string,
    targetKind: string | null,
    targetId: string | null,
    reason: string | null,
    detail: unknown,
  ): void {
    const list = state.audits.get(tournamentId) ?? [];
    list.push({
      id: list.length + 1000,
      tournament_id: tournamentId,
      occurred_at: Date.now(),
      actor_type: "ORGANIZER",
      action,
      target_kind: targetKind,
      target_id: targetId,
      reason,
      detail,
    });
    state.audits.set(tournamentId, list);
  }

  const fetchMock = vi.fn(
    async (input: unknown, init?: RequestInit): Promise<Response> => {
      const url =
        typeof input === "string"
          ? input
          : input instanceof URL
            ? input.toString()
            : (input as Request).url;
      const method = (init?.method ?? "GET").toUpperCase();
      let body: Record<string, unknown> = {};
      if (typeof init?.body === "string" && init.body.length > 0) {
        try {
          body = JSON.parse(init.body) as Record<string, unknown>;
        } catch {
          body = {};
        }
      }
      state.calls.push({ method, url, body });
      const path = url.split("?")[0]!;
      const query = new URLSearchParams(url.split("?")[1] ?? "");
      let match = path.match(/^\/api\/admin\/tournaments\/([^/]+)$/);

      if (method === "GET" && path === "/api/config") {
        return jsonResponse(200, state.config);
      }

      if (method === "GET" && path === "/api/joinable") {
        return jsonResponse(200, {
          events: state.tournaments
            .filter((item) => item.state !== "COMPLETED")
            .map((item) => ({
              id: item.id,
              name: item.name,
              series_tag: item.series_tag,
              state: item.state,
              registration_open: item.registration_open,
              participant_count: item.participant_count,
            })),
        });
      }

      {
        const publicMatch = path.match(/^\/api\/t\/([^/]+)\/snapshot$/);
        if (publicMatch && method === "GET") {
          const envelope = envelopeFor(decodeURIComponent(publicMatch[1]!));
          return envelope
            ? jsonResponse(200, {
                tournament_id: envelope.tournament_id,
                revision: envelope.revision,
                snapshot: envelope.snapshot,
                me: null,
              })
            : jsonResponse(
                404,
                errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
              );
        }
      }

      if (path === "/api/admin/session") {
        if (method === "GET") {
          return state.authenticated
            ? jsonResponse(200, {
                authenticated: true,
                expires_at: Date.now() + 43_200_000,
              })
            : jsonResponse(
                401,
                errorBody("ADMIN_UNAUTHORIZED", "Organizer sign-in required"),
              );
        }
        if (method === "POST") {
          if (state.rateLimitLogin) {
            return jsonResponse(
              429,
              errorBody("RATE_LIMITED", "Too many failed attempts"),
            );
          }
          if (body.passcode === state.validPasscode) {
            state.authenticated = true;
            return jsonResponse(200, {
              authenticated: true,
              expires_at: Date.now() + 43_200_000,
            });
          }
          return jsonResponse(401, errorBody("INVALID_PASSCODE", "Wrong passcode"));
        }
      }

      if (method === "POST" && path === "/api/admin/session/leave") {
        state.authenticated = false;
        return jsonResponse(200, { authenticated: false });
      }

      if (method === "GET" && path === "/api/admin/tournaments") {
        let list = [...state.tournaments];
        const wantedState = query.get("state");
        const wantedSeries = query.get("series_tag");
        if (wantedState) list = list.filter((item) => item.state === wantedState);
        if (wantedSeries) {
          list = list.filter((item) => item.series_tag === wantedSeries);
        }
        return jsonResponse(200, { tournaments: list });
      }

      if (method === "POST" && path === "/api/admin/tournaments") {
        const preset = body.preset_id
          ? state.presets.find((item) => item.id === body.preset_id) ?? null
          : null;
        const id = "t-new-" + (++state.counters.tournament);
        const created = makeSummary({
          id,
          name:
            typeof body.name === "string" && body.name.length > 0
              ? body.name
              : preset?.name ?? "New Tournament",
          series_tag:
            body.series_tag !== undefined
              ? (body.series_tag as string | null)
              : preset?.series_tag ?? null,
          format:
            (body.format as TournamentFormat | undefined) ??
            preset?.format ??
            "SWISS_TOP_CUT",
          state: "LOBBY",
          registration_open: true,
          round_count:
            typeof body.round_count === "number"
              ? body.round_count
              : preset?.swiss_rounds ?? 3,
          top_cut_size:
            typeof body.top_cut_size === "number"
              ? body.top_cut_size
              : preset?.top_cut_size ?? null,
          current_round: 0,
          participant_count: 0,
          revision: 0,
          created_at: Date.now(),
          preset_id: preset?.id ?? null,
          tables_count: preset?.tables_count ?? null,
        });
        state.tournaments.push(created);
        envelopeFor(id);
        appendAudit(id, "TOURNAMENT_CREATED", "tournament", id, null, null);
        return jsonResponse(201, { tournament: created });
      }

      {
        const cloneMatch = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/clone$/);
        if (cloneMatch && method === "POST") {
          const source = state.tournaments.find(
            (item) => item.id === decodeURIComponent(cloneMatch[1]!),
          );
          if (!source) {
            return jsonResponse(
              404,
              errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
            );
          }
          const id = "t-new-" + (++state.counters.tournament);
          const created = makeSummary({
            ...source,
            id,
            state: "LOBBY",
            registration_open: true,
            current_round: 0,
            participant_count: 0,
            revision: 0,
            created_at: Date.now(),
            started_at: null,
            completed_at: null,
            credential_purged_at: null,
            archived_at: null,
          });
          state.tournaments.push(created);
          envelopeFor(id);
          appendAudit(id, "RUN_AGAIN", "tournament", id, null, {
            source_tournament_id: source.id,
          });
          return jsonResponse(201, { tournament: created });
        }
      }

      if (match && method === "GET") {
        const envelope = envelopeFor(decodeURIComponent(match[1]!));
        return envelope
          ? jsonResponse(200, envelope)
          : jsonResponse(
              404,
              errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
            );
      }

      if (match && method === "PATCH") {
        const tournament = state.tournaments.find(
          (item) => item.id === decodeURIComponent(match![1]!),
        );
        if (!tournament) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        if (typeof body.name === "string") tournament.name = body.name;
        if (body.series_tag !== undefined) {
          tournament.series_tag = body.series_tag as string | null;
        }
        if (typeof body.round_count === "number") {
          tournament.round_count = body.round_count;
        }
        if (typeof body.top_cut_size === "number") {
          tournament.top_cut_size = body.top_cut_size;
        }
        syncTournament(tournament.id);
        return jsonResponse(200, { tournament });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/audit$/);
      if (match && method === "GET") {
        const id = decodeURIComponent(match[1]!);
        return jsonResponse(200, {
          events: state.audits.get(id) ?? [],
          next_before_id: null,
        });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/start$/);
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const tournament = state.tournaments.find((item) => item.id === id);
        const envelope = envelopeFor(id);
        if (!tournament || !envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        tournament.state = "IN_PROGRESS";
        tournament.registration_open = false;
        tournament.started_at = Date.now();
        tournament.current_round = Math.max(1, tournament.current_round);
        const revision = syncTournament(id);
        return jsonResponse(200, {
          revision,
          state: "IN_PROGRESS",
          snapshot: envelope.snapshot,
        });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/conclude$/);
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const tournament = state.tournaments.find((item) => item.id === id);
        const envelope = envelopeFor(id);
        if (!tournament || !envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        tournament.state = "COMPLETED";
        tournament.registration_open = false;
        tournament.completed_at = Date.now();
        tournament.credential_purged_at = Date.now();
        envelope.active_participant_sessions = 0;
        envelope.active_recovery_tokens = 0;
        const revision = syncTournament(id);
        return jsonResponse(200, {
          state: "COMPLETED",
          revision,
          completed_at: tournament.completed_at,
          credential_purged_at: tournament.credential_purged_at,
        });
      }

      match = path.match(
        /^\/api\/admin\/tournaments\/([^/]+)\/matches\/([^/]+)\/resolve$/,
      );
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const matchId = decodeURIComponent(match[2]!);
        const envelope = envelopeFor(id);
        if (!envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        const target = findMatch(envelope, matchId);
        if (!target) {
          return jsonResponse(404, errorBody("MATCH_NOT_FOUND", "Match not found"));
        }
        target.status = "CONFIRMED";
        target.winner_id = body.winner_id as string;
        target.resolved_by = "ADMIN_OVERRIDE";
        target.completed_at = Date.now();
        const revision = syncTournament(id);
        appendAudit(
          id,
          "MATCH_OVERRIDE",
          "match",
          matchId,
          typeof body.reason === "string" ? body.reason : null,
          { match_id: matchId, winner_id: body.winner_id },
        );
        return jsonResponse(200, { match: target, revision });
      }

      match = path.match(
        /^\/api\/admin\/tournaments\/([^/]+)\/matches\/([^/]+)\/swap-seats$/,
      );
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const matchId = decodeURIComponent(match[2]!);
        const envelope = envelopeFor(id);
        if (!envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        const target = findMatch(envelope, matchId);
        if (!target) {
          return jsonResponse(404, errorBody("MATCH_NOT_FOUND", "Match not found"));
        }
        if (target.seats.length === 2) {
          target.seats = [
            { slot: 0, participant_id: target.seats[1]!.participant_id },
            { slot: 1, participant_id: target.seats[0]!.participant_id },
          ];
        }
        const revision = syncTournament(id);
        appendAudit(id, "SEATS_SWAPPED", "match", matchId, null, { match_id: matchId });
        return jsonResponse(200, { match: target, revision });
      }

      match = path.match(
        /^\/api\/admin\/tournaments\/([^/]+)\/rounds\/([^/]+)\/swap-seats$/,
      );
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const roundId = decodeURIComponent(match[2]!);
        const envelope = envelopeFor(id);
        const round = envelope?.snapshot.rounds.find((item) => item.id === roundId);
        if (!envelope || !round) {
          return jsonResponse(
            404,
            errorBody("ROUND_NOT_FOUND", "Round not found"),
          );
        }
        const seatA = body.seat_a as { match_id: string; slot: 0 | 1 };
        const seatB = body.seat_b as { match_id: string; slot: 0 | 1 };
        const matchA = round.matches.find((item) => item.id === seatA.match_id);
        const matchB = round.matches.find((item) => item.id === seatB.match_id);
        const seatOf = (target: MatchView | undefined, slot: 0 | 1) =>
          target?.seats.find((seat) => seat.slot === slot);
        const a = seatOf(matchA, seatA.slot);
        const b = seatOf(matchB, seatB.slot);
        if (a && b) {
          const temp = a.participant_id;
          a.participant_id = b.participant_id;
          b.participant_id = temp;
        }
        const revision = syncTournament(id);
        appendAudit(id, "SEATS_SWAPPED", "round", roundId, null, null);
        return jsonResponse(200, { revision });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/rounds\/([^/]+)\/bye$/);
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const roundId = decodeURIComponent(match[2]!);
        const envelope = envelopeFor(id);
        const round = envelope?.snapshot.rounds.find((item) => item.id === roundId);
        if (!envelope || !round) {
          return jsonResponse(404, errorBody("ROUND_NOT_FOUND", "Round not found"));
        }
        const bye = round.matches.find((item) => item.status === "BYE");
        if (bye) {
          bye.seats = [{ slot: 0, participant_id: body.participant_id as string }];
          bye.winner_id = body.participant_id as string;
        }
        const revision = syncTournament(id);
        appendAudit(id, "BYE_SWAPPED", "round", roundId, null, null);
        return jsonResponse(200, { round, revision, swapped_with: null });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/participants$/);
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const envelope = envelopeFor(id);
        if (!envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        const participant = makeParticipant(
          "p-new-" + (++state.counters.participant),
          String(body.display_name ?? "Late Player"),
          envelope.snapshot.participants.length + 1,
        );
        participant.entry_round = envelope.snapshot.tournament.current_round + 1;
        envelope.snapshot.participants.push(participant);
        const tournament = state.tournaments.find((item) => item.id === id);
        if (tournament) {
          tournament.participant_count = envelope.snapshot.participants.filter(
            (item) => item.status === "ACTIVE",
          ).length;
        }
        const revision = syncTournament(id);
        appendAudit(id, "PARTICIPANT_ADDED", "participant", participant.id, null, null);
        return jsonResponse(201, { participant, revision });
      }

      match = path.match(
        /^\/api\/admin\/tournaments\/([^/]+)\/participants\/([^/]+)$/,
      );
      if (match && method === "PATCH") {
        const id = decodeURIComponent(match[1]!);
        const participantId = decodeURIComponent(match[2]!);
        const envelope = envelopeFor(id);
        const participant = envelope?.snapshot.participants.find(
          (item) => item.id === participantId,
        );
        if (!envelope || !participant) {
          return jsonResponse(
            404,
            errorBody("PARTICIPANT_NOT_FOUND", "Participant not found"),
          );
        }
        participant.display_name = String(body.display_name ?? participant.display_name);
        const revision = syncTournament(id);
        appendAudit(id, "PARTICIPANT_RENAMED", "participant", participantId, null, null);
        return jsonResponse(200, { participant, revision });
      }

      match = path.match(
        /^\/api\/admin\/tournaments\/([^/]+)\/participants\/([^/]+)\/(drop|reenter|recovery)$/,
      );
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const participantId = decodeURIComponent(match[2]!);
        const action = match[3]!;
        const envelope = envelopeFor(id);
        if (!envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        if (action === "recovery") {
          const recovery = makeRecovery(participantId);
          state.lastRecovery = recovery;
          appendAudit(id, "RECOVERY_ISSUED", "participant", participantId, null, null);
          return jsonResponse(201, { recovery });
        }
        const participant = envelope.snapshot.participants.find(
          (item) => item.id === participantId,
        );
        if (!participant) {
          return jsonResponse(
            404,
            errorBody("PARTICIPANT_NOT_FOUND", "Participant not found"),
          );
        }
        if (action === "drop") {
          participant.status = "DROPPED";
          participant.dropped_at = Date.now();
        } else {
          participant.status = "ACTIVE";
          participant.dropped_at = null;
          participant.entry_round = envelope.snapshot.tournament.current_round + 1;
        }
        const revision = syncTournament(id);
        return jsonResponse(200, { participant, revision });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/counter-checkin$/);
      if (match && method === "POST") {
        const id = decodeURIComponent(match[1]!);
        const envelope = envelopeFor(id);
        if (!envelope) {
          return jsonResponse(
            404,
            errorBody("TOURNAMENT_NOT_FOUND", "Tournament not found"),
          );
        }
        const participant = makeParticipant(
          "p-counter-" + (++state.counters.participant),
          String(body.display_name ?? "Counter Player"),
          envelope.snapshot.participants.length + 1,
        );
        envelope.snapshot.participants.push(participant);
        const recovery = makeRecovery(participant.id);
        state.lastRecovery = recovery;
        const revision = syncTournament(id);
        return jsonResponse(201, {
          participant,
          recovery,
          attendance_recorded: Boolean(body.record_attendance),
          revision,
        });
      }

      match = path.match(/^\/api\/admin\/tournaments\/([^/]+)\/export$/);
      if (match && method === "GET") {
        return jsonResponse(200, { export_version: "1.0", tournaments: [] });
      }

      if (method === "GET" && path === "/api/admin/regulars") {
        return jsonResponse(200, { aliases: state.regulars });
      }

      if (method === "POST" && path === "/api/admin/regulars/merge") {
        const source = state.regulars.find((item) => item.id === body.source_id);
        const target = state.regulars.find((item) => item.id === body.target_id);
        if (!source || !target) {
          return jsonResponse(404, errorBody("REGULAR_NOT_FOUND", "Alias not found"));
        }
        const moved = source.attendance_count;
        target.attendance_count += moved;
        target.last_seen_at = Math.max(target.last_seen_at, source.last_seen_at);
        source.merged_into_id = target.id;
        appendAudit("", "REGULARS_MERGED", "regular_alias", target.id, null, {
          moved,
        });
        return jsonResponse(200, { target, source_id: source.id, moved });
      }

      match = path.match(/^\/api\/admin\/regulars\/([^/]+)\/forget$/);
      if (match && method === "POST") {
        const alias = state.regulars.find(
          (item) => item.id === decodeURIComponent(match![1]!),
        );
        if (!alias) {
          return jsonResponse(404, errorBody("REGULAR_NOT_FOUND", "Alias not found"));
        }
        const previousName = alias.display_alias;
        state.counters.anon += 1;
        alias.display_alias = "Anonymous Player #" + state.counters.anon;
        alias.anonymized_at = Date.now();
        let participantsAnonymized = 0;
        for (const envelope of state.envelopes.values()) {
          for (const participant of envelope.snapshot.participants) {
            if (participant.display_name === previousName) {
              participant.display_name = alias.display_alias;
              participantsAnonymized += 1;
            }
          }
        }
        return jsonResponse(200, {
          alias,
          anon_label: alias.display_alias,
          participants_anonymized: participantsAnonymized,
        });
      }

      if (method === "GET" && path === "/api/admin/presets") {
        return jsonResponse(200, { presets: state.presets });
      }

      if (method === "POST" && path === "/api/admin/presets") {
        const preset: PresetView = {
          id: "preset-new-" + (++state.counters.preset),
          name: String(body.name ?? "Preset"),
          format: (body.format as TournamentFormat | undefined) ?? "SWISS_TOP_CUT",
          swiss_rounds:
            typeof body.swiss_rounds === "number" ? body.swiss_rounds : null,
          top_cut_size:
            typeof body.top_cut_size === "number" ? body.top_cut_size : null,
          tables_count:
            typeof body.tables_count === "number" ? body.tables_count : null,
          series_tag: typeof body.series_tag === "string" ? body.series_tag : null,
          created_at: Date.now(),
          updated_at: Date.now(),
        };
        state.presets.push(preset);
        return jsonResponse(201, { preset });
      }

      match = path.match(/^\/api\/admin\/presets\/([^/]+)\/run$/);
      if (match && method === "POST") {
        const preset = state.presets.find(
          (item) => item.id === decodeURIComponent(match![1]!),
        );
        if (!preset) {
          return jsonResponse(404, errorBody("PRESET_NOT_FOUND", "Preset not found"));
        }
        const id = "t-new-" + (++state.counters.tournament);
        const created = makeSummary({
          id,
          name:
            typeof body.name === "string" && body.name.length > 0
              ? body.name
              : preset.name,
          series_tag:
            typeof body.series_tag === "string"
              ? body.series_tag
              : preset.series_tag,
          format: preset.format,
          state: "LOBBY",
          registration_open: true,
          round_count: preset.swiss_rounds ?? 3,
          top_cut_size: preset.top_cut_size,
          participant_count: 0,
          revision: 0,
          created_at: Date.now(),
          preset_id: preset.id,
          tables_count: preset.tables_count,
        });
        state.tournaments.push(created);
        envelopeFor(id);
        return jsonResponse(201, { tournament: created });
      }

      match = path.match(/^\/api\/admin\/presets\/([^/]+)$/);
      if (match && method === "DELETE") {
        const id = decodeURIComponent(match[1]!);
        state.presets = state.presets.filter((item) => item.id !== id);
        return jsonResponse(200, { deleted: true });
      }

      if (path === "/api/admin/settings") {
        if (method === "GET") return jsonResponse(200, state.settings);
        if (method === "PATCH") {
          if (typeof body.regulars_retention_days === "number") {
            state.settings.regulars_retention_days = body.regulars_retention_days;
          }
          if (typeof body.tournament_retention_days === "number") {
            state.settings.tournament_retention_days = body.tournament_retention_days;
          }
          return jsonResponse(200, state.settings);
        }
      }

      if (path === "/api/admin/tv-pin") {
        if (method === "POST") {
          const tournamentId = body.tournament_id as string;
          state.settings.tv_pinned_tournament_id = tournamentId;
          return jsonResponse(200, {
            tournament_id: tournamentId,
            pinned_at: Date.now(),
            revision: 1,
          });
        }
        if (method === "DELETE") {
          state.settings.tv_pinned_tournament_id = null;
          return jsonResponse(200, { tournament_id: null });
        }
      }

      return jsonResponse(
        404,
        errorBody("NOT_FOUND", "No mock route for " + method + " " + path),
      );
    },
  );

  return {
    state,
    fetchMock,
    install(): void {
      vi.stubGlobal("fetch", fetchMock);
    },
  };
}

/* ------------------------------------------------------------------ */
/* Helpers                                                             */
/* ------------------------------------------------------------------ */

function spyOnStorage() {
  return [
    vi.spyOn(Storage.prototype, "getItem"),
    vi.spyOn(Storage.prototype, "setItem"),
    vi.spyOn(Storage.prototype, "removeItem"),
    vi.spyOn(Storage.prototype, "clear"),
  ];
}

function expectNoStorage(spies: ReturnType<typeof spyOnStorage>): void {
  for (const spy of spies) expect(spy).not.toHaveBeenCalled();
  expect(document.cookie).toBe("");
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

/* ------------------------------------------------------------------ */
/* Tests                                                               */
/* ------------------------------------------------------------------ */

function cardFor(container: HTMLElement, matchId: string): HTMLElement {
  const node = container.querySelector(`article[data-match-id="${matchId}"]`);
  if (!node) throw new Error("match card not rendered: " + matchId);
  return node as HTMLElement;
}

function wordCard(name: string): HTMLElement {
  const cards = within(screen.getByTestId("players-view")).getAllByRole("listitem");
  const found = cards.find((card) => card.textContent?.includes(name));
  if (!found) throw new Error("player card not found: " + name);
  return found;
}

async function openLiveWorkspace(): Promise<ReturnType<typeof createBackend>> {
  const backend = createBackend();
  backend.install();
  render(<TournamentManager />);
  await screen.findByTestId("rail-event-t-live");
  await screen.findByTestId("organizer-active");
  await screen.findByTestId("rail-event-t-past");
  await waitFor(() =>
    expect(screen.getByTestId("rail-event-t-live").getAttribute("aria-current")).toBe("true"),
  );
  return backend;
}

describe("AppWorkspace organizer auth", () => {
  it("unlocks through the passcode modal and signs in through the cookie-only API", async () => {
    const backend = createBackend({ authenticated: false });
    backend.install();
    const storageSpies = spyOnStorage();

    render(<TournamentManager />);
    fireEvent.click(await screen.findByRole("button", { name: "Unlock Organizer" }));

    const passcode = await screen.findByLabelText("Passcode");
    expect(passcode.getAttribute("type")).toBe("password");
    expect(passcode.getAttribute("autocomplete")).toBe("off");

    fireEvent.change(passcode, { target: { value: "wrongpass" } });
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    expect(await screen.findByText(/that passcode didn't work/i)).toBeTruthy();

    fireEvent.change(passcode, { target: { value: "letmein123" } });
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));

    expect(await screen.findByTestId("organizer-active")).toBeTruthy();
    expect(await screen.findByTestId("rail-event-t-live")).toBeTruthy();
    expect(await screen.findByTestId("rail-event-t-past")).toBeTruthy();
    expect(
      backend.state.calls.some(
        (call) =>
          call.method === "POST" &&
          call.url === "/api/admin/session" &&
          call.body.passcode === "letmein123",
      ),
    ).toBe(true);
    expectNoStorage(storageSpies);
  });

  it("explains a rate-limited login lockout clearly", async () => {
    const backend = createBackend({ authenticated: false, rateLimitLogin: true });
    backend.install();
    render(<TournamentManager />);

    fireEvent.click(await screen.findByRole("button", { name: "Unlock Organizer" }));
    const passcode = await screen.findByLabelText("Passcode");
    fireEvent.change(passcode, { target: { value: "letmein123" } });
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));

    expect(await screen.findByText(/locked for a short cool-down/i)).toBeTruthy();
    expect(screen.queryByTestId("organizer-active")).toBeNull();
  });
});

describe("AppWorkspace shell and rail", () => {
  it("groups live/registering/past events, hides past from spectators, and has zero Pin to TV buttons", async () => {
    const locked = createBackend({ authenticated: false });
    locked.install();
    render(<TournamentManager />);
    await screen.findByTestId("rail-event-t-live");
    expect(screen.getByRole("heading", { name: "LIVE" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "REGISTERING" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "PAST" })).toBeNull();
    expect(screen.queryByTestId("rail-event-t-past")).toBeNull();
    expect(screen.queryByRole("button", { name: /pin to tv/i })).toBeNull();
    cleanup();

    const backend = await openLiveWorkspace();
    expect(screen.getByRole("heading", { name: "LIVE" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "REGISTERING" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "PAST" })).toBeTruthy();
    expect(screen.getByTestId("rail-event-t-past")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /pin to tv/i })).toBeNull();
    expect(screen.getByRole("link", { name: "TV Tab" }).getAttribute("href")).toBe(
      "/t/t-live/display",
    );
    expect(backend.state.calls.some((call) => call.url.includes("tv-pin"))).toBe(false);
    expectNoStorage(spyOnStorage());
  });

  it("keeps past events lightweight: CSV export only, plus theme switching", async () => {
    await openLiveWorkspace();
    fireEvent.click(await screen.findByTestId("rail-event-t-past"));
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Summer Showdown" })).toBeTruthy(),
    );
    fireEvent.click(await screen.findByRole("button", { name: "Event menu" }));
    expect(screen.getByRole("menuitem", { name: "Export CSV" })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Export JSON" })).toBeNull();
    expect(screen.getByRole("menuitemradio", { name: /Tavern Dark/ })).toBeTruthy();
    fireEvent.click(screen.getByRole("menuitemradio", { name: /Tavern Dark/ }));
    expect(screen.getByTestId("app-workspace").getAttribute("data-backplate")).toBe(
      "02-spiderverse-tavern",
    );
  });

  it("opens the Join QR modal with the same-origin event QR SVG and join URL", async () => {
    await openLiveWorkspace();
    const joinQr = await screen.findByRole("button", { name: "Join QR" });
    await waitFor(() => expect((joinQr as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(joinQr);
    const dialog = await screen.findByRole("dialog", { name: "Join Friday Night Swiss" });
    const image = within(dialog).getByRole("img", { name: "Join QR for Friday Night Swiss" });
    expect(image.getAttribute("src")).toBe("/api/t/t-live/join-qr.svg");
    expect(within(dialog).getByText(ORIGIN + "/t/t-live/join")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: /Join Friday/ })).toBeNull());
  });

  it("creates a new event from the modal and runs again after confirmation", async () => {
    const backend = await openLiveWorkspace();
    fireEvent.click(await screen.findByRole("button", { name: "+ NEW EVENT" }));
    const dialog = await screen.findByRole("dialog", { name: "New Event" });
    fireEvent.change(within(dialog).getByLabelText("Event name"), {
      target: { value: "Thursday Draft" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create Event" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments" &&
            call.body.name === "Thursday Draft" &&
            call.body.format === "SWISS_TOP_CUT" &&
            call.body.round_count === 3 &&
            call.body.open_registration === true,
        ),
      ).toBe(true),
    );
    await screen.findByTestId("rail-event-t-new-1");
    const createdCall = backend.state.calls.find(
      (call) => call.method === "POST" && call.url === "/api/admin/tournaments",
    );
    expect(createdCall?.body).not.toHaveProperty("participants");
    expect(createdCall?.body).not.toHaveProperty("credentials");

    // Select the live event again, then Run Again from the ⋯ menu.
    fireEvent.click(screen.getByTestId("rail-event-t-live"));
    await waitFor(() =>
      expect(screen.getByRole("heading", { level: 1, name: "Friday Night Swiss" })).toBeTruthy(),
    );
    fireEvent.click(await screen.findByRole("button", { name: "Event menu" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Run Again" }));
    const confirm = await screen.findByRole("dialog", { name: "Run Again?" });
    expect(confirm.textContent).toContain("same format, fresh roster");
    fireEvent.click(within(confirm).getByRole("button", { name: "Run Again" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/clone",
        ),
      ).toBe(true),
    );
    // The clone is a fresh LOBBY event selected immediately in the rail.
    await screen.findByTestId("rail-event-t-new-2");
    await waitFor(() =>
      expect(screen.getByTestId("rail-event-t-new-2").getAttribute("aria-current")).toBe("true"),
    );
  });

  it("enters Present Mode and exits cleanly with Escape", async () => {
    await openLiveWorkspace();
    await waitFor(() => expect(cardFor(document.body, "m-disputed")).toBeTruthy());
    fireEvent.click(await screen.findByRole("button", { name: "Present" }));
    const root = screen.getByTestId("app-workspace");
    expect(root.getAttribute("data-present")).toBe("true");
    expect(screen.queryByRole("button", { name: "+ NEW EVENT" })).toBeNull();
    expect(screen.getByRole("button", { name: "Exit Present (Esc)" })).toBeTruthy();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(root.getAttribute("data-present")).toBe("false"));
    expect(screen.getByRole("button", { name: "+ NEW EVENT" })).toBeTruthy();
  });
});

describe("Match Inspector live operations", () => {
  it("overrides a DISPUTED match with a winner and reason from the Inspector", async () => {
    const backend = await openLiveWorkspace();
    await waitFor(() => expect(cardFor(document.body, "m-disputed")).toBeTruthy());

    fireEvent.click(
      within(cardFor(document.body, "m-disputed")).getByRole("button", {
        name: /Inspect match/,
      }),
    );
    const inspector = await screen.findByTestId("match-inspector");
    expect(within(inspector).getByText(/Result mismatch/i)).toBeTruthy();

    fireEvent.change(within(inspector).getByLabelText("Winner"), {
      target: { value: "p-2" },
    });
    fireEvent.change(within(inspector).getByLabelText("Reason (required)"), {
      target: { value: "Both players agreed Ravi won" },
    });
    fireEvent.click(within(inspector).getByRole("button", { name: "Override Result" }));

    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/matches/m-disputed/resolve" &&
            call.body.winner_id === "p-2" &&
            call.body.reason === "Both players agreed Ravi won" &&
            typeof call.body.expected_revision === "number",
        ),
      ).toBe(true),
    );
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("match-inspector")).toBeNull());
  });

  it("swaps seats between OPEN matches and assigns a BYE from the Inspector", async () => {
    const backend = await openLiveWorkspace();
    await waitFor(() => expect(cardFor(document.body, "m-open")).toBeTruthy());
    fireEvent.click(
      within(cardFor(document.body, "m-open")).getByRole("button", { name: /Inspect match/ }),
    );
    const inspector = await screen.findByTestId("match-inspector");

    fireEvent.change(within(inspector).getByLabelText("Seat A"), {
      target: { value: "m-open|0" },
    });
    fireEvent.change(within(inspector).getByLabelText("Seat B"), {
      target: { value: "m-open|1" },
    });
    fireEvent.click(within(inspector).getByRole("button", { name: "Swap Seats" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/rounds/r-2/swap-seats" &&
            JSON.stringify(call.body.seat_a) === JSON.stringify({ match_id: "m-open", slot: 0 }) &&
            JSON.stringify(call.body.seat_b) === JSON.stringify({ match_id: "m-open", slot: 1 }),
        ),
      ).toBe(true),
    );

    fireEvent.change(within(inspector).getByLabelText("Player"), {
      target: { value: "p-6" },
    });
    fireEvent.click(within(inspector).getByRole("button", { name: "Assign / Swap BYE" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/rounds/r-2/bye" &&
            call.body.participant_id === "p-6",
        ),
      ).toBe(true),
    );
  });

  it("starts a LOBBY tournament from the Check-In stage and offers Conclude once live", async () => {
    const backend = await openLiveWorkspace();
    fireEvent.click(await screen.findByTestId("rail-event-t-lobby"));
    await waitFor(() => expect(screen.getByTestId("rail-event-t-lobby").getAttribute("aria-current")).toBe("true"));
    const start = await screen.findByRole("button", { name: "SHUFFLE & START ROUND 1" });
    await waitFor(() => expect((start as HTMLButtonElement).disabled).toBe(false));
    expect(await screen.findByRole("heading", { name: "SCAN TO JOIN" })).toBeTruthy();
    expect(await screen.findByText(/PLAYERS · 2/)).toBeTruthy();
    expect(await screen.findByText("Ada")).toBeTruthy();
    expect(await screen.findByText("Bo")).toBeTruthy();
    fireEvent.click(start);
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-lobby/start",
        ),
      ).toBe(true),
    );
    await waitFor(() => {
      fireEvent.click(screen.getByRole("button", { name: "Event menu" }));
    });
    expect(await screen.findByRole("menuitem", { name: "Conclude Event…" })).toBeTruthy();
  });

  it("requires the force checkbox before concluding a LIVE event with unresolved matches", async () => {
    const backend = await openLiveWorkspace();
    await waitFor(() => expect(cardFor(document.body, "m-disputed")).toBeTruthy());
    fireEvent.click(await screen.findByRole("button", { name: "Event menu" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Conclude Event…" }));
    const dialog = await screen.findByRole("dialog", { name: "Conclude Event?" });
    expect(dialog.textContent).toContain("purges every participant session cookie and recovery token");
    const confirm = within(dialog).getByRole("button", { name: "Confirm Conclude" }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    const force = within(dialog).getByLabelText(/Force conclude/);
    fireEvent.click(force);
    expect(confirm.disabled).toBe(false);
    fireEvent.click(confirm);
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/conclude" &&
            call.body.force === true,
        ),
      ).toBe(true),
    );
  });
});

describe("Players workspace", () => {
  it("searches, renames, drops/re-enters, mints recovery QRs, and counter check-ins", async () => {
    const backend = await openLiveWorkspace();
    await screen.findByRole("tab", { name: /Players \(8\)/ });
    fireEvent.click(screen.getByRole("tab", { name: /Players \(8\)/ }));
    const players = await screen.findByTestId("players-view");

    // Search narrows the roster.
    fireEvent.change(within(players).getByLabelText("Search players"), {
      target: { value: "Owen" },
    });
    expect(within(players).getAllByRole("listitem")).toHaveLength(1);
    fireEvent.change(within(players).getByLabelText("Search players"), { target: { value: "" } });

    // Rename Maya.
    fireEvent.click(within(wordCard("Maya")).getByRole("button", { name: "Rename" }));
    const renameDialog = await screen.findByRole("dialog", { name: "Maya" });
    fireEvent.change(within(renameDialog).getByLabelText("Display name"), {
      target: { value: "Maya Prime" },
    });
    fireEvent.click(within(renameDialog).getByRole("button", { name: "Save Name" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "PATCH" &&
            call.url === "/api/admin/tournaments/t-live/participants/p-1" &&
            call.body.display_name === "Maya Prime",
        ),
      ).toBe(true),
    );
    await screen.findByText("Maya Prime");

    // Recovery QR for Maya.
    fireEvent.click(within(wordCard("Maya Prime")).getByRole("button", { name: "Recovery QR" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/participants/p-1/recovery",
        ),
      ).toBe(true),
    );
    const recoveryDialog = await screen.findByTestId("recovery-modal");
    expect(within(recoveryDialog).getByText(/revokes the old phone session/i)).toBeTruthy();
    const timer = within(recoveryDialog).getByRole("timer");
    expect(timer.textContent).toMatch(/^(5:00|4:5\d)$/);
    fireEvent.click(within(recoveryDialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByTestId("recovery-modal")).toBeNull());

    // Drop and re-enter Owen.
    fireEvent.click(within(wordCard("Owen")).getByRole("button", { name: "Drop" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/participants/p-5/drop",
        ),
      ).toBe(true),
    );
    await waitFor(() =>
      expect(within(wordCard("Owen")).getByRole("button", { name: "Re-enter" })).toBeTruthy(),
    );
    fireEvent.click(within(wordCard("Owen")).getByRole("button", { name: "Re-enter" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/participants/p-5/reenter",
        ),
      ).toBe(true),
    );

    // Counter check-in mints a single-use pass QR.
    fireEvent.click(screen.getByRole("button", { name: "+ Late Join / Counter Check-In" }));
    const counter = await screen.findByRole("dialog", { name: "Counter Check-In" });
    fireEvent.change(within(counter).getByLabelText("Player alias"), {
      target: { value: "Late Wren" },
    });
    fireEvent.click(within(counter).getByRole("button", { name: "Mint Pass QR" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-live/counter-checkin" &&
            call.body.display_name === "Late Wren" &&
            call.body.record_attendance === true,
        ),
      ).toBe(true),
    );
    const passDialog = await screen.findByTestId("recovery-modal");
    expect(within(passDialog).getByRole("timer").textContent).toMatch(/^(5:00|4:5\d)$/);
    fireEvent.click(within(passDialog).getByRole("button", { name: "Close" }));
  });
});

describe("Regulars workspace", () => {
  it("keeps the privacy promise and performs retention, merge, forget and quick check-in", async () => {
    const backend = await openLiveWorkspace();
    const storageSpies = spyOnStorage();

    fireEvent.click(await screen.findByRole("button", { name: "Regulars" }));
    const regularsView = await screen.findByTestId("regulars-view");
    expect(
      screen.getByTestId("regulars-privacy-badge").textContent?.replace(/\s+/g, " "),
    ).toContain(
      "Local tally only — no browser tracking. Inactive aliases auto-anonymize after 90d.",
    );
    expect(within(regularsView).getByRole("columnheader", { name: "Alias" })).toBeTruthy();
    expect(within(regularsView).getByRole("columnheader", { name: "Events attended" })).toBeTruthy();
    expect(within(regularsView).getByRole("columnheader", { name: "Last seen" })).toBeTruthy();
    expect(within(regularsView).queryByRole("columnheader", { name: /email/i })).toBeNull();

    const retention = await within(regularsView).findByLabelText("Retention");
    fireEvent.change(retention, { target: { value: "30" } });
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "PATCH" &&
            call.url === "/api/admin/settings" &&
            call.body.regulars_retention_days === 30,
        ),
      ).toBe(true),
    );
    await waitFor(() => expect((retention as HTMLSelectElement).value).toBe("30"));

    // Merge Ravi into Maya via the modal.
    fireEvent.click(within(regularsView).getByRole("button", { name: "Merge Aliases" }));
    const mergeDialog = await screen.findByRole("dialog", { name: "Merge Aliases" });
    fireEvent.change(within(mergeDialog).getByLabelText("Source alias (to retire)"), {
      target: { value: "a-ravi" },
    });
    fireEvent.change(within(mergeDialog).getByLabelText("Target alias (kept)"), {
      target: { value: "a-maya" },
    });
    fireEvent.click(within(mergeDialog).getByRole("button", { name: "Merge Aliases" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/regulars/merge" &&
            call.body.source_id === "a-ravi" &&
            call.body.target_id === "a-maya",
        ),
      ).toBe(true),
    );
    await waitFor(() => expect(screen.queryByRole("row", { name: /Ravi/ })).toBeNull());

    // Forget / Anonymize Nia after a plain confirmation.
    const niaRow = screen.getByRole("row", { name: /Nia/ });
    fireEvent.click(within(niaRow).getByRole("button", { name: "Forget / Anonymize" }));
    const forgetConfirm = await screen.findByRole("group", { name: "Confirm forget Nia" });
    expect(within(forgetConfirm).getByText(/Anonymous Player #N/)).toBeTruthy();
    expect(within(forgetConfirm).getByText(/cannot be undone/i)).toBeTruthy();
    fireEvent.click(within(forgetConfirm).getByRole("button", { name: "Confirm" }));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/regulars/a-nia/forget",
        ),
      ).toBe(true),
    );
    await screen.findByRole("row", { name: /Anonymous Player #1/ });

    // Quick check-in on the selected active event mints a 5-min pass QR.
    const tournamentSelect = await within(regularsView).findByLabelText("Check in to");
    await waitFor(() => expect((tournamentSelect as HTMLSelectElement).value).toBe("t-live"));
    fireEvent.change(tournamentSelect, { target: { value: "t-lobby" } });
    fireEvent.change(within(regularsView).getByLabelText("Player alias for check-in"), {
      target: { value: "Walkup Wren" },
    });
    fireEvent.click(screen.getByTestId("regulars-quick-checkin"));
    await waitFor(() =>
      expect(
        backend.state.calls.some(
          (call) =>
            call.method === "POST" &&
            call.url === "/api/admin/tournaments/t-lobby/counter-checkin" &&
            call.body.display_name === "Walkup Wren" &&
            call.body.record_attendance === true,
        ),
      ).toBe(true),
    );
    const modal = await screen.findByTestId("recovery-modal");
    expect(within(modal).getByText(/revokes the old phone session/i)).toBeTruthy();
    expect(within(modal).getByRole("timer").textContent).toMatch(/^(5:00|4:5\d)$/);
    fireEvent.click(within(modal).getByRole("button", { name: "Close" }));
    expectNoStorage(storageSpies);
  });
});

describe("Audit Log modal", () => {
  it("shows only the selected event's immutable events, with secrets and names stripped", async () => {
    await openLiveWorkspace();
    fireEvent.click(await screen.findByRole("button", { name: "Event menu" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Audit Log" }));
    const dialog = await screen.findByRole("dialog", { name: /Audit Log — Friday Night Swiss/ });
    await within(dialog).findByText("MATCH_OVERRIDE");
    expect(within(dialog).getByText("ROUND_FORCED_REMATCH")).toBeTruthy();
    expect(within(dialog).queryByText("OTHER_TOURNAMENT_EVENT")).toBeNull();
    expect(within(dialog).getAllByText("Organizer").length).toBeGreaterThan(0);
    const body = dialog.textContent ?? "";
    expect(body).not.toContain("supersecret-token-value");
    expect(body).not.toContain("participant_name");
    expect(body).not.toContain("Maya");
  });
});

describe("AppWorkspace preview mode", () => {
  it("renders the full fixture — rail, bracket and open Inspector — with zero network calls", () => {
    const seed = seedData();
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    const previewData: TournamentManagerPreviewData = {
      authenticated: true,
      tournaments: seed.tournaments,
      presets: seed.presets,
      regulars: seed.regulars,
      settings: seed.settings,
      config: seed.config,
      snapshot: seed.envelopes["t-live"]!.snapshot,
      auditEvents: seed.audits["t-live"],
      selectedTournamentId: "t-live",
      initialView: "bracket",
      initialInspectorMatchId: "m-disputed",
    };

    render(<TournamentManager previewData={previewData} />);

    const bracketTab = screen.getByRole("tab", { name: "Bracket" });
    expect(bracketTab.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("rail-event-t-live")).toBeTruthy();
    expect(screen.getByTestId("rail-event-t-past")).toBeTruthy();
    const inspector = screen.getByTestId("match-inspector");
    expect(inspector).toBeTruthy();
    expect(within(inspector).getByText(/Result mismatch/i)).toBeTruthy();
    expect(screen.getByRole("button", { name: /1 DISPUTE — REVIEW/ })).toBeTruthy();
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});
