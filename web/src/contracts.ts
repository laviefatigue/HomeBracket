/**
 * HomeBracket wire contracts — hand-maintained mirror of crates/hb-core/src/dto.rs.
 * Wire fields are snake_case; enum values and error codes are UPPER_SNAKE.
 * CONTRACT_VERSION is checked against GET /api/config at boot.
 */
export const CONTRACT_VERSION = 1 as const;

export const TOURNAMENT_FORMATS = [
  "SWISS_TOP_CUT",
  "SINGLE_ELIMINATION",
] as const;
export type TournamentFormat = (typeof TOURNAMENT_FORMATS)[number];
/** Short alias used by some surfaces. */
export type Format = TournamentFormat;

export const TOURNAMENT_STATES = ["LOBBY", "IN_PROGRESS", "COMPLETED"] as const;
export type TournamentState = (typeof TOURNAMENT_STATES)[number];
/** Short alias used by some surfaces. */
export type TournamentStatus = TournamentState;

export const PARTICIPANT_STATUSES = ["REGISTERED", "ACTIVE", "DROPPED"] as const;
export type ParticipantStatus = (typeof PARTICIPANT_STATUSES)[number];

export const ROUND_STAGES = ["SWISS", "TOP_CUT", "ELIMINATION"] as const;
export type RoundStage = (typeof ROUND_STAGES)[number];

export const ROUND_STATUSES = ["SCHEDULED", "ACTIVE", "COMPLETED"] as const;
export type RoundStatus = (typeof ROUND_STATUSES)[number];

export const MATCH_STATUSES = [
  "SCHEDULED",
  "OPEN",
  "PENDING_CONFIRM",
  "DISPUTED",
  "CONFIRMED",
  "BYE",
  "VOIDED",
] as const;
export type MatchStatus = (typeof MATCH_STATUSES)[number];

export const RESOLVED_BY_VALUES = [
  "DUAL_CONFIRM",
  "ADMIN_OVERRIDE",
  "BYE",
] as const;
export type ResultSource = (typeof RESOLVED_BY_VALUES)[number];
/** Short alias used by some surfaces. */
export type ResolvedBy = ResultSource;

export const OUTCOMES = ["WIN", "LOSS"] as const;
export type Outcome = (typeof OUTCOMES)[number];

export const AUDIT_ACTOR_TYPES = ["ORGANIZER", "SYSTEM"] as const;
export type AuditActorType = (typeof AUDIT_ACTOR_TYPES)[number];

export const SSE_EVENT_NAMES = [
  "snapshot",
  "revision",
  "tv_pinned",
  "tournament.completed",
  "ping",
] as const;
export type SseEventName = (typeof SSE_EVENT_NAMES)[number];

/** Epoch milliseconds. All live API timestamps use this unit. */
export type EpochMs = number;

export interface TournamentView {
  id: string;
  name: string;
  series_tag: string | null;
  format: TournamentFormat;
  state: TournamentState;
  registration_open: boolean;
  round_count: number;
  top_cut_size: number | null;
  current_round: number;
  max_participants: number;
  revision: number;
  created_at: EpochMs;
  started_at: EpochMs | null;
  completed_at: EpochMs | null;
  credential_purged_at: EpochMs | null;
}

export interface ParticipantView {
  id: string;
  display_name: string;
  seed: number;
  status: ParticipantStatus;
  entry_round: number;
  joined_at: EpochMs;
  dropped_at: EpochMs | null;
}

export interface SeatView {
  slot: 0 | 1;
  participant_id: string;
}
/** Short alias used by some surfaces. */
export type MatchSeatView = SeatView;

export interface SubmissionView {
  participant_id: string;
  outcome: Outcome;
  submitted_at: EpochMs;
}

export interface MatchView {
  id: string;
  round_id: string;
  round_number: number;
  match_index: number;
  table_number: number | null;
  status: MatchStatus;
  seats: SeatView[];
  next_match_id: string | null;
  next_slot: 0 | 1 | null;
  winner_id: string | null;
  resolved_by: ResultSource | null;
  completed_at: EpochMs | null;
  submission_count: number;
  my_submission: SubmissionView | null;
}

export interface RoundView {
  id: string;
  number: number;
  stage: RoundStage;
  status: RoundStatus;
  forced_rematch: boolean;
  created_at: EpochMs;
  completed_at: EpochMs | null;
  matches: MatchView[];
}

export interface StandingRow {
  rank: number;
  participant_id: string;
  display_name: string;
  seed: number;
  status: ParticipantStatus;
  match_points: number;
  wins: number;
  losses: number;
  byes: number;
  omw_pct: number;
  oomw_pct: number;
}

export interface TournamentSnapshot {
  tournament: TournamentView;
  participants: ParticipantView[];
  rounds: RoundView[];
  standings: StandingRow[];
  server_time: EpochMs;
}

export interface RoundRef {
  id: string;
  number: number;
  stage: RoundStage;
}

export interface ParticipantSessionView {
  participant: ParticipantView;
  session_expires_at: EpochMs;
  current_round: RoundRef | null;
  current_match: MatchView | null;
  bye: boolean;
}

export interface SnapshotEnvelope {
  tournament_id: string | null;
  revision: number;
  snapshot: TournamentSnapshot | null;
  me: ParticipantSessionView | null;
}

export interface TournamentSummary {
  id: string;
  name: string;
  series_tag: string | null;
  format: TournamentFormat;
  state: TournamentState;
  registration_open: boolean;
  round_count: number;
  top_cut_size: number | null;
  current_round: number;
  participant_count: number;
  revision: number;
  created_at: EpochMs;
  started_at: EpochMs | null;
  completed_at: EpochMs | null;
  credential_purged_at: EpochMs | null;
  preset_id: string | null;
  seed: number;
  tables_count: number | null;
  archived_at: EpochMs | null;
}

export interface AdminSnapshotEnvelope {
  tournament_id: string;
  revision: number;
  snapshot: TournamentSnapshot;
  submissions_by_match: Record<string, SubmissionView[]>;
  active_participant_sessions: number;
  active_recovery_tokens: number;
}

export interface PresetView {
  id: string;
  name: string;
  format: TournamentFormat;
  swiss_rounds: number | null;
  top_cut_size: number | null;
  tables_count: number | null;
  series_tag: string | null;
  created_at: EpochMs;
  updated_at: EpochMs;
}

export interface RegularAliasView {
  id: string;
  display_alias: string;
  first_seen_at: EpochMs;
  last_seen_at: EpochMs;
  attendance_count: number;
  merged_into_id: string | null;
  anonymized_at: EpochMs | null;
}

export interface AuditEventView {
  id: number;
  tournament_id: string | null;
  occurred_at: EpochMs;
  actor_type: AuditActorType;
  action: string;
  target_kind: string | null;
  target_id: string | null;
  reason: string | null;
  detail: unknown;
}

export interface RecoveryView {
  id: string;
  url: string;
  svg: string;
  expires_at: EpochMs;
}

export interface JoinResponse {
  participant: ParticipantView;
  tournament_id: string;
  session_expires_at: EpochMs;
  already_joined: boolean;
}

export interface ReportResponse {
  match: MatchView;
  submission: SubmissionView;
  revision: number;
}

export interface CancelSubmitResponse {
  match: MatchView;
  revision: number;
}

export interface RecoveryRedeemResponse {
  tournament_id: string;
  participant_id: string;
  display_name: string;
  session_expires_at: EpochMs;
}

export interface AdminSessionResponse {
  authenticated: boolean;
  expires_at: EpochMs;
}

export interface Limits {
  max_participants_default: number;
  max_participants_hard: number;
  max_display_name_graphemes: number;
  max_tournament_name_graphemes: number;
  max_series_tag_graphemes: number;
  max_preset_name_graphemes: number;
  session_ttl_seconds: number;
  recovery_ttl_seconds: number;
  sse_global_max: number;
  sse_per_tournament_max: number;
  sse_per_session_max: number;
}

export interface ServerConfigResponse {
  api_version: number;
  public_url: string;
  lan_url: string | null;
  join_url: string;
  tv_url: string;
  admin_url: string;
  controller_display_name: string | null;
  limits: Limits;
  formats: TournamentFormat[];
  export_version: string;
}

export interface ErrorBody {
  code: string;
  message: string;
  details?: { revision?: number; [key: string]: unknown };
}

export interface ApiErrorResponse {
  error: ErrorBody;
}
/** Short alias used by some surfaces. */
export type ApiError = ApiErrorResponse;

export interface HealthResponse {
  status: "OK";
  version: string;
  schema_version: number;
}

export interface JoinableEvent {
  id: string;
  name: string;
  series_tag: string | null;
  state: TournamentState;
  registration_open: boolean;
  participant_count: number;
}

export interface PublicActiveResponse {
  events: JoinableEvent[];
}

export interface AdminSettings {
  regulars_retention_days: number;
  tournament_retention_days: number;
  controller_display_name: string | null;
  anon_counter: number;
  tv_pinned_tournament_id: string | null;
}

/* ---- Requests (all deny_unknown_fields on the Rust side) ---- */

export interface JoinRequest {
  display_name: string;
}

export interface ReportRequest {
  outcome: Outcome;
  expected_revision?: number;
}

export interface ResolveRequest {
  winner_id: string;
  reason: string;
  expected_revision?: number;
}

export interface CreateTournamentRequest {
  name: string;
  series_tag?: string | null;
  format?: TournamentFormat;
  round_count?: number;
  top_cut_size?: number;
  /** C8 / B13: stored on the event and copied by Run Again; constrains no pairing. */
  tables_count?: number;
  max_participants?: number;
  preset_id?: string;
  open_registration?: boolean;
}

export interface UpdateTournamentRequest {
  name?: string;
  series_tag?: string | null;
  round_count?: number;
  top_cut_size?: number;
  max_participants?: number;
}

export interface RenameRequest {
  display_name: string;
}

export interface ConcludeRequest {
  force?: boolean;
}

export interface StartTournamentRequest {
  seed?: number;
}

export interface DeleteEventRequest {
  confirm_name: string;
}

export interface ByeSwapRequest {
  participant_id: string;
}

export interface SwapSeatRef {
  match_id: string;
  slot: 0 | 1;
}

export interface SwapRoundSeatsRequest {
  seat_a: SwapSeatRef;
  seat_b: SwapSeatRef;
}

export interface CounterCheckinRequest {
  display_name: string;
  record_attendance?: boolean;
}

export interface TallyRequest {
  participant_ids: string[];
}

export interface MergeRegularsRequest {
  source_id: string;
  target_id: string;
}

export interface ManualAttendanceRequest {
  display_alias: string;
  tournament_id: string;
  participant_id?: string;
}

export interface SettingsPatchRequest {
  regulars_retention_days?: number;
  tournament_retention_days?: number;
  controller_display_name?: string;
}

export interface AdminLoginRequest {
  passcode: string;
}

export interface PasscodeChangeRequest {
  new_passcode: string;
}

export interface CreatePresetRequest {
  name: string;
  format: TournamentFormat;
  swiss_rounds?: number;
  top_cut_size?: number;
  tables_count?: number;
  series_tag?: string;
}

export interface UpdatePresetRequest {
  name?: string;
  format?: TournamentFormat;
  swiss_rounds?: number;
  top_cut_size?: number;
  tables_count?: number;
  series_tag?: string;
}

export interface RunPresetRequest {
  name?: string;
  series_tag?: string;
}

export interface TvPinRequest {
  tournament_id: string;
}

/* ---- SSE payloads ---- */

export interface RevisionEvent {
  tournament_id: string;
  revision: number;
}

export interface TvPinnedEvent {
  tournament_id: string | null;
  revision: number;
  pinned_at: EpochMs | null;
}

export interface CompletedEvent {
  tournament_id: string;
  revision: number;
  completed_at: EpochMs;
}

export interface PingEvent {
  server_time: EpochMs;
}

export interface AdminSnapshot {
  tournaments: TournamentSummary[];
}

export type SseEvent =
  | { event: "snapshot"; data: SnapshotEnvelope }
  | { event: "revision"; data: RevisionEvent }
  | { event: "tv_pinned"; data: TvPinnedEvent }
  | { event: "tournament.completed"; data: CompletedEvent }
  | { event: "ping"; data: PingEvent };

/* ---- Runtime field allowlists (mirror of the Rust DTO shape) ---- */

export const CONTRACT_FIELDS = {
  TournamentView: [
    "id", "name", "series_tag", "format", "state", "registration_open",
    "round_count", "top_cut_size", "current_round", "max_participants",
    "revision", "created_at", "started_at", "completed_at", "credential_purged_at",
  ],
  ParticipantView: [
    "id", "display_name", "seed", "status", "entry_round", "joined_at", "dropped_at",
  ],
  SeatView: ["slot", "participant_id"],
  SubmissionView: ["participant_id", "outcome", "submitted_at"],
  MatchView: [
    "id", "round_id", "round_number", "match_index", "table_number", "status",
    "seats", "next_match_id", "next_slot", "winner_id", "resolved_by",
    "completed_at", "submission_count", "my_submission",
  ],
  RoundView: [
    "id", "number", "stage", "status", "forced_rematch", "created_at",
    "completed_at", "matches",
  ],
  StandingRow: [
    "rank", "participant_id", "display_name", "seed", "status", "match_points",
    "wins", "losses", "byes", "omw_pct", "oomw_pct",
  ],
  TournamentSnapshot: [
    "tournament", "participants", "rounds", "standings", "server_time",
  ],
  RoundRef: ["id", "number", "stage"],
  ParticipantSessionView: [
    "participant", "session_expires_at", "current_round", "current_match", "bye",
  ],
  SnapshotEnvelope: ["tournament_id", "revision", "snapshot", "me"],
  TournamentSummary: [
    "id", "name", "series_tag", "format", "state", "registration_open",
    "round_count", "top_cut_size", "current_round", "participant_count",
    "revision", "created_at", "started_at", "completed_at", "credential_purged_at",
    "preset_id", "seed", "tables_count", "archived_at",
  ],
  AdminSnapshotEnvelope: [
    "tournament_id", "revision", "snapshot", "submissions_by_match",
    "active_participant_sessions", "active_recovery_tokens",
  ],
  PresetView: [
    "id", "name", "format", "swiss_rounds", "top_cut_size", "tables_count",
    "series_tag", "created_at", "updated_at",
  ],
  RegularAliasView: [
    "id", "display_alias", "first_seen_at", "last_seen_at", "attendance_count",
    "merged_into_id", "anonymized_at",
  ],
  AuditEventView: [
    "id", "tournament_id", "occurred_at", "actor_type", "action", "target_kind",
    "target_id", "reason", "detail",
  ],
  RecoveryView: ["id", "url", "svg", "expires_at"],
  JoinResponse: [
    "participant", "tournament_id", "session_expires_at", "already_joined",
  ],
  ReportResponse: ["match", "submission", "revision"],
  CancelSubmitResponse: ["match", "revision"],
  RecoveryRedeemResponse: [
    "tournament_id", "participant_id", "display_name", "session_expires_at",
  ],
  AdminSessionResponse: ["authenticated", "expires_at"],
  Limits: [
    "max_participants_default", "max_participants_hard", "max_display_name_graphemes",
    "max_tournament_name_graphemes", "max_series_tag_graphemes",
    "max_preset_name_graphemes", "session_ttl_seconds", "recovery_ttl_seconds",
    "sse_global_max", "sse_per_tournament_max", "sse_per_session_max",
  ],
  ServerConfigResponse: [
    "api_version", "public_url", "lan_url", "join_url", "tv_url", "admin_url",
    "controller_display_name", "limits", "formats", "export_version",
  ],
  ErrorBody: ["code", "message", "details"],
  JoinableEvent: [
    "id", "name", "series_tag", "state", "registration_open", "participant_count",
  ],
  AdminSettings: [
    "regulars_retention_days", "tournament_retention_days",
    "controller_display_name", "anon_counter", "tv_pinned_tournament_id",
  ],
  RevisionEvent: ["tournament_id", "revision"],
  TvPinnedEvent: ["tournament_id", "revision", "pinned_at"],
  CompletedEvent: ["tournament_id", "revision", "completed_at"],
  PingEvent: ["server_time"],
  AdminSnapshot: ["tournaments"],
} as const;

/* ---- Monotonic revision sync ---- */

/**
 * Apply an envelope only when it does not regress the revision. A lower
 * revision is stale (an older response or buffered SSE frame) and the
 * previous value wins; equal or higher revisions are authoritative.
 */
export function applyRevisionSnapshot<T extends { revision: number }>(
  previous: T | null | undefined,
  next: T,
): T {
  if (previous != null && next.revision < previous.revision) return previous;
  return next;
}

/* ---- Defensive runtime parsers (no external dependency) ---- */

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isNullableString(value: unknown): value is string | null {
  return value === null || typeof value === "string";
}

export function isTournamentFormat(value: unknown): value is TournamentFormat {
  return typeof value === "string" && (TOURNAMENT_FORMATS as readonly string[]).includes(value);
}

export function parseSnapshotEnvelope(json: unknown): SnapshotEnvelope | null {
  if (!isRecord(json)) return null;
  if (!isNullableString(json.tournament_id)) return null;
  if (typeof json.revision !== "number" || !Number.isFinite(json.revision)) return null;
  const snapshot = json.snapshot;
  if (snapshot !== null) {
    if (!isRecord(snapshot)) return null;
    const tournament = snapshot.tournament;
    if (!isRecord(tournament) || typeof tournament.id !== "string") return null;
    if (!isTournamentFormat(tournament.format)) return null;
    if (typeof tournament.state !== "string") return null;
    if (!Array.isArray(snapshot.participants) || !Array.isArray(snapshot.rounds)) return null;
    if (!Array.isArray(snapshot.standings)) return null;
    if (typeof snapshot.server_time !== "number") return null;
  }
  const me = json.me;
  if (me !== null) {
    if (!isRecord(me) || !isRecord(me.participant)) return null;
    if (typeof me.participant.id !== "string") return null;
    if (typeof me.session_expires_at !== "number") return null;
  }
  return json as unknown as SnapshotEnvelope;
}

export function parseAdminSnapshot(json: unknown): AdminSnapshot | null {
  if (!isRecord(json) || !Array.isArray(json.tournaments)) return null;
  for (const item of json.tournaments) {
    if (!isRecord(item) || typeof item.id !== "string") return null;
    if (!isTournamentFormat(item.format)) return null;
  }
  return json as unknown as AdminSnapshot;
}

export function parseSseEvent(name: string, data: unknown): SseEvent | null {
  switch (name) {
    case "snapshot": {
      const envelope = parseSnapshotEnvelope(data);
      return envelope ? { event: "snapshot", data: envelope } : null;
    }
    case "revision": {
      if (!isRecord(data) || typeof data.tournament_id !== "string") return null;
      if (typeof data.revision !== "number") return null;
      return { event: "revision", data: data as unknown as RevisionEvent };
    }
    case "tv_pinned": {
      if (!isRecord(data) || !isNullableString(data.tournament_id)) return null;
      if (typeof data.revision !== "number") return null;
      if (!(data.pinned_at === null || typeof data.pinned_at === "number")) return null;
      return { event: "tv_pinned", data: data as unknown as TvPinnedEvent };
    }
    case "tournament.completed": {
      if (!isRecord(data) || typeof data.tournament_id !== "string") return null;
      if (typeof data.revision !== "number") return null;
      if (typeof data.completed_at !== "number") return null;
      return { event: "tournament.completed", data: data as unknown as CompletedEvent };
    }
    case "ping": {
      if (!isRecord(data) || typeof data.server_time !== "number") return null;
      return { event: "ping", data: data as unknown as PingEvent };
    }
    default:
      return null;
  }
}
