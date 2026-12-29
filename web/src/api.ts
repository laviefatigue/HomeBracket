import {
  parseAdminSnapshot,
  parseSnapshotEnvelope,
  parseSseEvent,
  type AdminSessionResponse,
  type AdminSettings,
  type AdminSnapshot,
  type AdminSnapshotEnvelope,
  type ApiErrorResponse,
  type AuditEventView,
  type ByeSwapRequest,
  type CancelSubmitResponse,
  type CompletedEvent,
  type ConcludeRequest,
  type CounterCheckinRequest,
  type CreatePresetRequest,
  type CreateTournamentRequest,
  type EpochMs,
  type HealthResponse,
  type JoinRequest,
  type JoinResponse,
  type ManualAttendanceRequest,
  type MatchView,
  type Outcome,
  type ParticipantSessionView,
  type ParticipantView,
  type PresetView,
  type PublicActiveResponse,
  type RecoveryRedeemResponse,
  type RecoveryView,
  type RegularAliasView,
  type RenameRequest,
  type ReportRequest,
  type ReportResponse,
  type ResolveRequest,
  type RevisionEvent,
  type RoundView,
  type ServerConfigResponse,
  type SettingsPatchRequest,
  type SnapshotEnvelope,
  type SseEvent,
  type StartTournamentRequest,
  type SwapRoundSeatsRequest,
  type TallyRequest,
  type TournamentFormat,
  type TournamentSnapshot,
  type TournamentState,
  type TournamentSummary,
  type TvPinnedEvent,
  type UpdatePresetRequest,
  type UpdateTournamentRequest,
} from "./contracts";

/* ------------------------------------------------------------------ */
/* Typed errors + cookie-only fetch transport                          */
/* ------------------------------------------------------------------ */

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly details?: { revision?: number; [key: string]: unknown };

  constructor(
    status: number,
    code: string,
    message: string,
    details?: { revision?: number; [key: string]: unknown },
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.details = details;
  }

  get revision(): number | undefined {
    return this.details?.revision;
  }

  static is(error: unknown): error is ApiError {
    return error instanceof ApiError;
  }

  static isCode(error: unknown, code: string): boolean {
    return error instanceof ApiError && error.code === code;
  }
}

function errorFromResponse(status: number, body: unknown, rawText: string): ApiError {
  if (isRecord(body) && isRecord(body.error)) {
    const bodyError = body.error as unknown as ApiErrorResponse["error"];
    const code = typeof bodyError.code === "string" ? bodyError.code : "HTTP_ERROR";
    const message =
      typeof bodyError.message === "string" ? bodyError.message : "Request failed";
    const details = isRecord(bodyError.details)
      ? (bodyError.details as { revision?: number; [key: string]: unknown })
      : undefined;
    return new ApiError(status, code, message, details);
  }
  return new ApiError(
    status,
    `HTTP_${status}`,
    rawText.trim().length > 0 ? rawText.trim() : `Request failed (${status})`,
  );
}

type HttpMethod = "GET" | "POST" | "PATCH" | "DELETE";

interface RequestOptions {
  method?: HttpMethod;
  body?: unknown;
  signal?: AbortSignal;
}

async function parseResponseBody(response: Response): Promise<{ parsed: unknown; raw: string }> {
  const raw = await response.text();
  if (raw.length === 0) return { parsed: undefined, raw };
  try {
    return { parsed: JSON.parse(raw) as unknown, raw };
  } catch {
    return { parsed: undefined, raw };
  }
}

/**
 * Same-origin JSON transport. The browser sends the HttpOnly session cookie
 * automatically (credentials: "same-origin"); this code never reads or writes
 * any cookie or storage. Mutations always send JSON so the server-side
 * same-origin + JSON CSRF guard can admit them.
 */
async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const method = options.method ?? "GET";
  const headers: Record<string, string> = { Accept: "application/json" };
  const init: RequestInit = {
    method,
    credentials: "same-origin",
    headers,
    signal: options.signal,
  };
  if (method !== "GET") {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(options.body ?? {});
  }
  const response = await fetch(path, init);
  const { parsed, raw } = await parseResponseBody(response);
  if (!response.ok) throw errorFromResponse(response.status, parsed, raw);
  return parsed as T;
}

async function requestBlob(path: string): Promise<Blob> {
  const response = await fetch(path, {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json, text/csv, */*" },
  });
  if (!response.ok) {
    const { parsed, raw } = await parseResponseBody(response);
    throw errorFromResponse(response.status, parsed, raw);
  }
  return response.blob();
}

const enc = (value: string): string => encodeURIComponent(value);
const tPath = (tid: string): string => `/api/t/${enc(tid)}`;
const adminPath = (tid: string): string => `/api/admin/tournaments/${enc(tid)}`;
const presetPath = (pid: string): string => `/api/admin/presets/${enc(pid)}`;

function withQuery(path: string, params: Record<string, string | number | boolean | undefined>): string {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined) query.set(key, String(value));
  }
  const text = query.toString();
  return text.length > 0 ? `${path}?${text}` : path;
}

/* ------------------------------------------------------------------ */
/* Response shapes without a named hb-core DTO                        */
/* ------------------------------------------------------------------ */

export interface StartTournamentResponse {
  revision: number;
  state: TournamentState;
  snapshot: TournamentSnapshot;
}

export interface ConcludeResponse {
  state: "COMPLETED";
  revision: number;
  completed_at: EpochMs;
  credential_purged_at: EpochMs;
}

export interface TournamentListResponse {
  tournaments: TournamentSummary[];
}

export interface TournamentResponse {
  tournament: TournamentSummary;
}

export interface ParticipantRevisionResponse {
  participant: ParticipantView;
  revision: number;
}

export interface DropParticipantResponse extends ParticipantRevisionResponse {
  forfeited_match_id?: string | null;
}

export interface ParticipantForgetResponse {
  participant: ParticipantView;
  anon_label: string;
  revision: number;
}

export interface RecoveryIssuedResponse {
  recovery: RecoveryView;
}

export interface CounterCheckinResponse {
  participant: ParticipantView;
  recovery: RecoveryView;
  attendance_recorded: boolean;
  revision: number;
}

export interface TallyResponse {
  recorded: number;
  aliases: RegularAliasView[];
}

export interface RegularAliasListResponse {
  aliases: RegularAliasView[];
}

export interface AttendanceResponse {
  alias: RegularAliasView;
  recorded: boolean;
}

export interface MergeRegularsResponse {
  target: RegularAliasView;
  source_id: string;
  moved: number;
}

export interface ForgetRegularResponse {
  alias: RegularAliasView;
  anon_label: string;
  participants_anonymized: number;
}

export interface AuditListResponse {
  events: AuditEventView[];
  next_before_id: number | null;
}

export interface PresetListResponse {
  presets: PresetView[];
}

export interface PresetResponse {
  preset: PresetView;
}

export interface DeletedResponse {
  deleted: boolean;
}

export interface MatchRevisionResponse {
  match: MatchView;
  revision: number;
}

export interface RoundRevisionResponse {
  round: RoundView;
  revision: number;
  swapped_with?: string | null;
}

export interface TvPinResponse {
  tournament_id: string;
  pinned_at: EpochMs;
  revision: number;
}

export interface TvUnpinResponse {
  tournament_id: null;
}

export interface RevokedSessionsResponse {
  revoked_sessions: number;
}

export interface LeaveResponse {
  left: boolean;
}

export interface ExpireResponse {
  expired: boolean;
}

export interface LogoutResponse {
  authenticated: boolean;
}

export interface PasscodeChangedResponse {
  changed: boolean;
}

export interface RedemptionResponse {
  tournament_id: string;
  participant_id: string;
  display_name: string;
  session_expires_at: EpochMs;
}

export interface DemoResetResponse {
  ok: boolean;
  lobby_id: string;
  live_id: string;
  past_id: string;
}

export interface DemoWalkInResponse {
  participant: ParticipantView;
  revision: number;
}

export interface DemoSimulateReportsResponse {
  summary: string;
  actions: string[];
  revision: number;
}

export interface DemoPhoneSessionResponse {
  ok: boolean;
  participant_id: string | null;
}

export interface AdminTournamentQuery {
  state?: TournamentState;
  series_tag?: string;
  limit?: number;
  offset?: number;
}

export interface AuditQuery {
  limit?: number;
  before_id?: number;
}

/* ------------------------------------------------------------------ */
/* Public + participant + recovery endpoints                          */
/* ------------------------------------------------------------------ */

export function getHealth(): Promise<HealthResponse> {
  return request<HealthResponse>("/api/health");
}

export function getConfig(): Promise<ServerConfigResponse> {
  return request<ServerConfigResponse>("/api/config");
}

/**
 * Demo-mode probe: GET /api/config once and read the demo-only response
 * header. The ServerConfigResponse body stays unchanged.
 */
export async function getConfigWithDemo(): Promise<{
  config: ServerConfigResponse;
  demoMode: boolean;
}> {
  const response = await fetch("/api/config", {
    method: "GET",
    credentials: "same-origin",
    headers: { Accept: "application/json" },
  });
  const { parsed, raw } = await parseResponseBody(response);
  if (!response.ok) throw errorFromResponse(response.status, parsed, raw);
  const demoMode =
    typeof response.headers?.get === "function" &&
    response.headers.get("X-HomeBracket-Demo") === "1";
  return { config: parsed as ServerConfigResponse, demoMode };
}

export function getJoinable(): Promise<PublicActiveResponse> {
  return request<PublicActiveResponse>("/api/joinable");
}

export function getSnapshot(tournamentId: string): Promise<SnapshotEnvelope> {
  return request<SnapshotEnvelope>(`${tPath(tournamentId)}/snapshot`);
}

export function getTvSnapshot(): Promise<SnapshotEnvelope> {
  return request<SnapshotEnvelope>("/api/tv/snapshot");
}

export function getSession(tournamentId: string): Promise<ParticipantSessionView> {
  return request<ParticipantSessionView>(`${tPath(tournamentId)}/session`);
}

/** DELETE-free session probe: 401 means "show the join view". */
export async function getSessionOrNull(
  tournamentId: string,
): Promise<ParticipantSessionView | null> {
  try {
    return await getSession(tournamentId);
  } catch (error) {
    if (error instanceof ApiError && error.status === 401) return null;
    throw error;
  }
}

export async function bootstrapSession(tournamentId: string): Promise<{
  authenticated: boolean;
  session: ParticipantSessionView | null;
}> {
  const session = await getSessionOrNull(tournamentId);
  return { authenticated: session !== null, session };
}

export function join(tournamentId: string, displayName: string): Promise<JoinResponse> {
  const body: JoinRequest = { display_name: displayName };
  return request<JoinResponse>(`${tPath(tournamentId)}/join`, {
    method: "POST",
    body,
  });
}

export function leave(tournamentId: string): Promise<LeaveResponse> {
  return request<LeaveResponse>(`${tPath(tournamentId)}/session/leave`, {
    method: "POST",
    body: {},
  });
}

export function expireSession(tournamentId: string): Promise<ExpireResponse> {
  return request<ExpireResponse>(`${tPath(tournamentId)}/session/expire`, {
    method: "POST",
    body: {},
  });
}

export function reportMatch(
  tournamentId: string,
  matchId: string,
  outcome: Outcome,
  expectedRevision?: number,
): Promise<ReportResponse> {
  const body: ReportRequest = { outcome };
  if (expectedRevision !== undefined) body.expected_revision = expectedRevision;
  return request<ReportResponse>(
    `${tPath(tournamentId)}/matches/${enc(matchId)}/report`,
    { method: "POST", body },
  );
}

export function cancelSubmit(
  tournamentId: string,
  matchId: string,
): Promise<CancelSubmitResponse> {
  return request<CancelSubmitResponse>(
    `${tPath(tournamentId)}/matches/${enc(matchId)}/cancel-submit`,
    { method: "POST", body: {} },
  );
}

export function redeemRecovery(code: string): Promise<RecoveryRedeemResponse> {
  return request<RecoveryRedeemResponse>("/api/recovery/redeem", {
    method: "POST",
    body: { code },
  });
}

/* ------------------------------------------------------------------ */
/* Demo-only endpoints (exist only when the server runs --demo)       */
/* ------------------------------------------------------------------ */

export function demoUnlock(): Promise<AdminSessionResponse> {
  return request<AdminSessionResponse>("/api/demo/unlock", {
    method: "POST",
    body: {},
  });
}

export function demoReset(): Promise<DemoResetResponse> {
  return request<DemoResetResponse>("/api/demo/reset", {
    method: "POST",
    body: {},
  });
}

export function demoWalkIn(tid: string): Promise<DemoWalkInResponse> {
  return request<DemoWalkInResponse>(`/api/demo/t/${enc(tid)}/walk-in`, {
    method: "POST",
    body: {},
  });
}

export function demoSimulateReports(tid: string): Promise<DemoSimulateReportsResponse> {
  return request<DemoSimulateReportsResponse>(`/api/demo/t/${enc(tid)}/simulate-reports`, {
    method: "POST",
    body: {},
  });
}

export function demoSetPhoneSession(
  tid: string,
  participantId: string | null,
): Promise<DemoPhoneSessionResponse> {
  return request<DemoPhoneSessionResponse>(`/api/demo/t/${enc(tid)}/phone-session`, {
    method: "POST",
    body: { participant_id: participantId },
  });
}

/* ------------------------------------------------------------------ */
/* Admin: session, tournaments, people, matches, regulars, presets    */
/* ------------------------------------------------------------------ */

export function adminLogin(passcode: string): Promise<AdminSessionResponse> {
  return request<AdminSessionResponse>("/api/admin/session", {
    method: "POST",
    body: { passcode },
  });
}

export function getAdminSession(): Promise<AdminSessionResponse> {
  return request<AdminSessionResponse>("/api/admin/session");
}

export function adminLogout(): Promise<LogoutResponse> {
  return request<LogoutResponse>("/api/admin/session/leave", {
    method: "POST",
    body: {},
  });
}

export function changeAdminPasscode(newPasscode: string): Promise<PasscodeChangedResponse> {
  return request<PasscodeChangedResponse>("/api/admin/passcode", {
    method: "POST",
    body: { new_passcode: newPasscode },
  });
}

export function listTournaments(
  query: AdminTournamentQuery = {},
): Promise<TournamentListResponse> {
  return request<TournamentListResponse>(
    withQuery("/api/admin/tournaments", {
      state: query.state,
      series_tag: query.series_tag,
      limit: query.limit,
      offset: query.offset,
    }),
  );
}

export function createTournament(
  body: CreateTournamentRequest,
): Promise<TournamentResponse> {
  return request<TournamentResponse>("/api/admin/tournaments", {
    method: "POST",
    body,
  });
}

export function getTournament(tournamentId: string): Promise<AdminSnapshotEnvelope> {
  return request<AdminSnapshotEnvelope>(adminPath(tournamentId));
}

/**
 * "Run Again" (AC-N7, B13): clones the event's settings into a fresh LOBBY
 * tournament — empty roster, zero carried-over credentials, and tables_count
 * preserved even for LOBBY Swiss events.
 */
export function cloneTournament(tournamentId: string): Promise<TournamentResponse> {
  return request<TournamentResponse>(`${adminPath(tournamentId)}/clone`, {
    method: "POST",
  });
}

export function updateTournament(
  tournamentId: string,
  body: UpdateTournamentRequest,
): Promise<TournamentResponse> {
  return request<TournamentResponse>(adminPath(tournamentId), {
    method: "PATCH",
    body,
  });
}

export function deleteTournament(
  tournamentId: string,
  confirmName: string,
): Promise<DeletedResponse> {
  return request<DeletedResponse>(adminPath(tournamentId), {
    method: "DELETE",
    body: { confirm_name: confirmName },
  });
}

export function startTournament(
  tournamentId: string,
  body: StartTournamentRequest = {},
): Promise<StartTournamentResponse> {
  return request<StartTournamentResponse>(`${adminPath(tournamentId)}/start`, {
    method: "POST",
    body,
  });
}

export function concludeTournament(
  tournamentId: string,
  body: ConcludeRequest = {},
): Promise<ConcludeResponse> {
  return request<ConcludeResponse>(`${adminPath(tournamentId)}/conclude`, {
    method: "POST",
    body,
  });
}

export function getAuditEvents(
  tournamentId: string,
  query: AuditQuery = {},
): Promise<AuditListResponse> {
  return request<AuditListResponse>(
    withQuery(`${adminPath(tournamentId)}/audit`, {
      limit: query.limit,
      before_id: query.before_id,
    }),
  );
}

export function exportTournament(
  tournamentId: string,
  format: "json" | "csv",
): Promise<Blob> {
  return requestBlob(
    withQuery(`${adminPath(tournamentId)}/export`, { format }),
  );
}

export function addParticipant(
  tournamentId: string,
  displayName: string,
): Promise<ParticipantRevisionResponse> {
  const body: RenameRequest = { display_name: displayName };
  return request<ParticipantRevisionResponse>(`${adminPath(tournamentId)}/participants`, {
    method: "POST",
    body,
  });
}

export function renameParticipant(
  tournamentId: string,
  participantId: string,
  displayName: string,
): Promise<ParticipantRevisionResponse> {
  const body: RenameRequest = { display_name: displayName };
  return request<ParticipantRevisionResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}`,
    { method: "PATCH", body },
  );
}

export function dropParticipant(
  tournamentId: string,
  participantId: string,
): Promise<DropParticipantResponse> {
  return request<DropParticipantResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/drop`,
    { method: "POST", body: {} },
  );
}

export function reenterParticipant(
  tournamentId: string,
  participantId: string,
): Promise<ParticipantRevisionResponse> {
  return request<ParticipantRevisionResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/reenter`,
    { method: "POST", body: {} },
  );
}

export function issueRecovery(
  tournamentId: string,
  participantId: string,
): Promise<RecoveryIssuedResponse> {
  return request<RecoveryIssuedResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/recovery`,
    { method: "POST", body: {} },
  );
}

export function revokeParticipantSessions(
  tournamentId: string,
  participantId: string,
): Promise<RevokedSessionsResponse> {
  return request<RevokedSessionsResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/sessions/revoke`,
    { method: "POST", body: {} },
  );
}

export function forgetParticipant(
  tournamentId: string,
  participantId: string,
): Promise<ParticipantForgetResponse> {
  return request<ParticipantForgetResponse>(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/forget`,
    { method: "POST", body: {} },
  );
}

export function exportParticipant(
  tournamentId: string,
  participantId: string,
): Promise<Blob> {
  return requestBlob(
    `${adminPath(tournamentId)}/participants/${enc(participantId)}/export`,
  );
}

export function resolveMatch(
  tournamentId: string,
  matchId: string,
  body: ResolveRequest,
): Promise<MatchRevisionResponse> {
  return request<MatchRevisionResponse>(
    `${adminPath(tournamentId)}/matches/${enc(matchId)}/resolve`,
    { method: "POST", body },
  );
}

export function swapMatchSeats(
  tournamentId: string,
  matchId: string,
): Promise<MatchRevisionResponse> {
  return request<MatchRevisionResponse>(
    `${adminPath(tournamentId)}/matches/${enc(matchId)}/swap-seats`,
    { method: "POST", body: {} },
  );
}

export function swapRoundSeats(
  tournamentId: string,
  roundId: string,
  body: SwapRoundSeatsRequest,
): Promise<{ revision: number }> {
  return request<{ revision: number }>(
    `${adminPath(tournamentId)}/rounds/${enc(roundId)}/swap-seats`,
    { method: "POST", body },
  );
}

export function swapBye(
  tournamentId: string,
  roundId: string,
  participantId: string,
): Promise<RoundRevisionResponse> {
  const body: ByeSwapRequest = { participant_id: participantId };
  return request<RoundRevisionResponse>(
    `${adminPath(tournamentId)}/rounds/${enc(roundId)}/bye`,
    { method: "POST", body },
  );
}

export function counterCheckin(
  tournamentId: string,
  displayName: string,
  recordAttendance?: boolean,
): Promise<CounterCheckinResponse> {
  const body: CounterCheckinRequest = { display_name: displayName };
  if (recordAttendance !== undefined) body.record_attendance = recordAttendance;
  return request<CounterCheckinResponse>(`${adminPath(tournamentId)}/counter-checkin`, {
    method: "POST",
    body,
  });
}

export function tallyRegulars(
  tournamentId: string,
  participantIds: string[],
): Promise<TallyResponse> {
  const body: TallyRequest = { participant_ids: participantIds };
  return request<TallyResponse>(`${adminPath(tournamentId)}/regulars/tally`, {
    method: "POST",
    body,
  });
}

export function listRegulars(includeMerged = false): Promise<RegularAliasListResponse> {
  return request<RegularAliasListResponse>(
    withQuery("/api/admin/regulars", { include_merged: includeMerged }),
  );
}

export function recordRegularAttendance(
  displayAlias: string,
  tournamentId: string,
  participantId?: string,
): Promise<AttendanceResponse> {
  const body: ManualAttendanceRequest = {
    display_alias: displayAlias,
    tournament_id: tournamentId,
  };
  if (participantId !== undefined) body.participant_id = participantId;
  return request<AttendanceResponse>("/api/admin/regulars/attendance", {
    method: "POST",
    body,
  });
}

export function mergeRegulars(
  sourceId: string,
  targetId: string,
): Promise<MergeRegularsResponse> {
  return request<MergeRegularsResponse>("/api/admin/regulars/merge", {
    method: "POST",
    body: { source_id: sourceId, target_id: targetId },
  });
}

export function forgetRegular(aliasId: string): Promise<ForgetRegularResponse> {
  return request<ForgetRegularResponse>(`/api/admin/regulars/${enc(aliasId)}/forget`, {
    method: "POST",
    body: {},
  });
}

export function exportRegulars(format: "json" | "csv"): Promise<Blob> {
  return requestBlob(withQuery("/api/admin/regulars/export", { format }));
}

export function exportRegular(aliasId: string): Promise<Blob> {
  return requestBlob(`/api/admin/regulars/${enc(aliasId)}/export`);
}

export function listPresets(): Promise<PresetListResponse> {
  return request<PresetListResponse>("/api/admin/presets");
}

export function createPreset(body: CreatePresetRequest): Promise<PresetResponse> {
  return request<PresetResponse>("/api/admin/presets", { method: "POST", body });
}

export function updatePreset(
  presetId: string,
  body: UpdatePresetRequest,
): Promise<PresetResponse> {
  return request<PresetResponse>(presetPath(presetId), { method: "PATCH", body });
}

export function deletePreset(presetId: string): Promise<DeletedResponse> {
  return request<DeletedResponse>(presetPath(presetId), {
    method: "DELETE",
    body: {},
  });
}

export function runPreset(
  presetId: string,
  body: { name?: string; series_tag?: string } = {},
): Promise<TournamentResponse> {
  return request<TournamentResponse>(`${presetPath(presetId)}/run`, {
    method: "POST",
    body,
  });
}

export function pinTv(tournamentId: string): Promise<TvPinResponse> {
  return request<TvPinResponse>("/api/admin/tv-pin", {
    method: "POST",
    body: { tournament_id: tournamentId },
  });
}

export function unpinTv(): Promise<TvUnpinResponse> {
  return request<TvUnpinResponse>("/api/admin/tv-pin", { method: "DELETE", body: {} });
}

export function getSettings(): Promise<AdminSettings> {
  return request<AdminSettings>("/api/admin/settings");
}

export function patchSettings(body: SettingsPatchRequest): Promise<AdminSettings> {
  return request<AdminSettings>("/api/admin/settings", { method: "PATCH", body });
}

/* Local SVG QR helpers (same-origin, locally generated by the Rust server). */
export function joinQrUrl(base?: "lan"): string {
  return base === "lan" ? "/api/join-qr.svg?base=lan" : "/api/join-qr.svg";
}

export function eventJoinQrUrl(tournamentId: string, base?: "lan"): string {
  const path = `${tPath(tournamentId)}/join-qr.svg`;
  return base === "lan" ? `${path}?base=lan` : path;
}

export function tvQrUrl(): string {
  return "/api/tv-qr.svg";
}

/* ------------------------------------------------------------------ */
/* SSE manager: one shared EventSource per URL, backoff reconnect,     */
/* authoritative snapshot resync, monotonic revision filtering.        */
/* ------------------------------------------------------------------ */

export type ConnectionState = "live" | "reconnecting" | "offline";

export interface EventSourceLike {
  readonly readyState: number;
  addEventListener(type: string, listener: (event: MessageEvent) => void): void;
  close(): void;
}

export interface SseDependencies {
  createEventSource(url: string): EventSourceLike;
  fetchJson(path: string): Promise<unknown>;
  setTimeout(handler: () => void, delayMs: number): unknown;
  clearTimeout(handle: unknown): void;
}

export interface SseHandlers {
  onSnapshot?(envelope: SnapshotEnvelope): void;
  onRevision?(event: RevisionEvent): void;
  onTvPinned?(event: TvPinnedEvent): void;
  onCompleted?(event: CompletedEvent): void;
  onStateChange?(state: ConnectionState): void;
  onError?(error: unknown): void;
}

export interface AdminSseHandlers {
  onAdminSnapshot?(snapshot: AdminSnapshot): void;
  onRevision?(event: RevisionEvent): void;
  onTvPinned?(event: TvPinnedEvent): void;
  onCompleted?(event: CompletedEvent): void;
  onStateChange?(state: ConnectionState): void;
  onError?(error: unknown): void;
}

export interface SseSubscription {
  readonly state: ConnectionState;
  close(): void;
}

type DeliveredEvent =
  | SseEvent
  | { event: "admin_snapshot"; data: AdminSnapshot };

interface StreamSubscriber {
  deliver(event: DeliveredEvent): void;
  onError?(error: unknown): void;
  onState?(state: ConnectionState): void;
}

interface StreamConfig {
  url: string;
  snapshotPath: string;
  kind: "tournament" | "tv" | "admin";
}

const RECONNECT_BASE_MS = 1000;
const RECONNECT_MAX_MS = 8000;
const SSE_NAMES = ["snapshot", "revision", "tv_pinned", "tournament.completed", "ping"] as const;

class SharedStream {
  private readonly subscribers = new Set<StreamSubscriber>();
  private source: EventSourceLike | null = null;
  private state: ConnectionState = "offline";
  private lastRevision = -1;
  private latestEnvelope: SnapshotEnvelope | null = null;
  private latestEnvelopeSerialized: string | null = null;
  private readonly adminRevisions = new Map<string, number>();
  private attempt = 0;
  private timer: unknown = null;
  private closed = false;
  private generation = 0;
  private resyncing = false;
  private resyncQueued = false;

  constructor(
    private readonly config: StreamConfig,
    private readonly deps: SseDependencies,
  ) {}

  get currentState(): ConnectionState {
    return this.state;
  }

  private tell(update: (subscriber: StreamSubscriber) => void): void {
    for (const subscriber of [...this.subscribers]) {
      try {
        update(subscriber);
      } catch {
        /* a broken listener must never take down siblings */
      }
    }
  }

  add(subscriber: StreamSubscriber): void {
    this.subscribers.add(subscriber);
    // Replay the latest authoritative snapshot and state to a late joiner.
    if (this.latestEnvelope) {
      subscriber.deliver({ event: "snapshot", data: this.latestEnvelope });
    }
    try {
      subscriber.onState?.(this.state);
    } catch {
      /* ignore listener error */
    }
    if (!this.closed && !this.source && this.timer === null) this.open();
  }

  remove(subscriber: StreamSubscriber): void {
    this.subscribers.delete(subscriber);
    if (this.subscribers.size === 0) this.close();
  }

  private setState(next: ConnectionState): void {
    if (this.state === next) return;
    this.state = next;
    this.tell((subscriber) => subscriber.onState?.(next));
  }

  private deliver(event: DeliveredEvent): void {
    this.tell((subscriber) => subscriber.deliver(event));
  }

  private reportError(error: unknown): void {
    this.tell((subscriber) => subscriber.onError?.(error));
  }

  private open(): void {
    if (this.closed || this.source !== null) return;
    const generation = ++this.generation;
    let source: EventSourceLike;
    try {
      source = this.deps.createEventSource(this.config.url);
    } catch (error) {
      this.reportError(error);
      this.scheduleReconnect();
      return;
    }
    this.source = source;

    source.addEventListener("open", () => {
      if (this.source !== source || generation !== this.generation) return;
      this.attempt = 0;
      this.setState("live");
      void this.resync(source);
    });

    source.addEventListener("error", () => {
      if (this.source !== source || generation !== this.generation) return;
      this.handleDisconnect();
    });

    for (const name of SSE_NAMES) {
      source.addEventListener(name, (event: MessageEvent) => {
        if (this.source !== source || generation !== this.generation) return;
        let data: unknown;
        try {
          data = JSON.parse(String(event.data)) as unknown;
        } catch {
          // Malformed SSE data never crashes the page: refetch the snapshot.
          void this.resync(source);
          return;
        }
        this.handleEvent(name, data, source);
      });
    }
  }

  private handleEvent(name: string, data: unknown, source: EventSourceLike): void {
    if (this.config.kind === "admin") {
      if (name === "snapshot") {
        const snapshot = parseAdminSnapshot(data);
        if (!snapshot) {
          void this.resync(source);
          return;
        }
        this.deliver({ event: "admin_snapshot", data: snapshot });
        return;
      }
      if (name === "revision") {
        const event = parseSseEvent(name, data);
        if (!event || event.event !== "revision") {
          void this.resync(source);
          return;
        }
        const known = this.adminRevisions.get(event.data.tournament_id) ?? -1;
        if (event.data.revision <= known) return;
        this.adminRevisions.set(event.data.tournament_id, event.data.revision);
        this.deliver(event);
        return;
      }
      const parsed = parseSseEvent(name, data);
      if (parsed && parsed.event !== "snapshot" && parsed.event !== "ping") {
        this.deliver(parsed);
      }
      return;
    }

    switch (name) {
      case "snapshot": {
        const envelope = parseSnapshotEnvelope(data);
        if (!envelope) {
          void this.resync(source);
          return;
        }
        this.acceptSnapshot(envelope);
        return;
      }
      case "revision": {
        const parsed = parseSseEvent(name, data);
        if (!parsed || parsed.event !== "revision") {
          void this.resync(source);
          return;
        }
        const revision = parsed.data.revision;
        // Suppress buffered/duplicate revisions at or below the snapshot.
        if (revision <= this.lastRevision) return;
        if (this.lastRevision < 0 || revision > this.lastRevision + 1) {
          // Gap (or no snapshot yet): refetch the authoritative snapshot.
          void this.resync(source);
          return;
        }
        this.lastRevision = revision;
        this.deliver(parsed);
        return;
      }
      case "tv_pinned":
      case "tournament.completed": {
        const parsed = parseSseEvent(name, data);
        if (parsed) this.deliver(parsed);
        return;
      }
      default:
        return;
    }
  }

  private acceptSnapshot(envelope: SnapshotEnvelope): void {
    // Monotonic guard: a stale snapshot never rolls the stream backwards.
    if (envelope.revision < this.lastRevision) return;
    // The server sends a snapshot on connect and our open-resync reads the
    // same snapshot; suppress an identical replay of the same revision.
    let serialized: string | null = null;
    try {
      serialized = JSON.stringify(envelope);
    } catch {
      serialized = null;
    }
    if (
      serialized !== null &&
      serialized === this.latestEnvelopeSerialized &&
      envelope.revision === this.lastRevision
    ) {
      return;
    }
    this.lastRevision = Math.max(this.lastRevision, envelope.revision);
    this.latestEnvelope = envelope;
    this.latestEnvelopeSerialized = serialized;
    this.deliver({ event: "snapshot", data: envelope });
  }

  /**
   * Authoritative snapshot read. Used on connect/reconnect and after a
   * revision gap or malformed frame. Never re-registers the participant;
   * the cookie is sent by the browser.
   */
  private async resync(source: EventSourceLike | null): Promise<void> {
    if (this.closed) return;
    if (this.resyncing) {
      this.resyncQueued = true;
      return;
    }
    this.resyncing = true;
    const startedGeneration = this.generation;
    try {
      const payload = await this.deps.fetchJson(this.config.snapshotPath);
      if (this.closed || startedGeneration !== this.generation) return;
      if (source !== null && this.source !== source) return;
      if (this.config.kind === "admin") {
        const snapshot = parseAdminSnapshot(payload);
        if (snapshot) this.deliver({ event: "admin_snapshot", data: snapshot });
        return;
      }
      const envelope = parseSnapshotEnvelope(payload);
      if (!envelope) {
        this.reportError(new Error("Invalid snapshot response"));
        return;
      }
      this.acceptSnapshot(envelope);
    } catch (error) {
      this.reportError(error);
    } finally {
      this.resyncing = false;
      if (this.resyncQueued && !this.closed) {
        this.resyncQueued = false;
        void this.resync(this.source);
      }
    }
  }

  private handleDisconnect(): void {
    if (this.closed) return;
    if (this.source) {
      try {
        this.source.close();
      } catch {
        /* ignore */
      }
      this.source = null;
    }
    const offline =
      typeof navigator !== "undefined" && (navigator as { onLine?: boolean }).onLine === false;
    this.setState(offline ? "offline" : "reconnecting");
    this.scheduleReconnect();
  }

  private scheduleReconnect(): void {
    if (this.closed || this.timer !== null) return;
    const delay = Math.min(
      RECONNECT_BASE_MS * 2 ** this.attempt,
      RECONNECT_MAX_MS,
    );
    this.attempt += 1;
    this.timer = this.deps.setTimeout(() => {
      this.timer = null;
      if (!this.closed && this.source === null) this.open();
    }, delay);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.generation += 1;
    if (this.timer !== null) {
      this.deps.clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.source) {
      try {
        this.source.close();
      } catch {
        /* ignore */
      }
      this.source = null;
    }
    this.setState("offline");
    this.subscribers.clear();
  }
}

function adaptHandlers(handlers: SseHandlers): StreamSubscriber {
  return {
    deliver(event: DeliveredEvent): void {
      switch (event.event) {
        case "snapshot":
          handlers.onSnapshot?.(event.data);
          break;
        case "revision":
          handlers.onRevision?.(event.data);
          break;
        case "tv_pinned":
          handlers.onTvPinned?.(event.data);
          break;
        case "tournament.completed":
          handlers.onCompleted?.(event.data);
          break;
        default:
          break;
      }
    },
    onError: handlers.onError,
    onState: handlers.onStateChange,
  };
}

function adaptAdminHandlers(handlers: AdminSseHandlers): StreamSubscriber {
  return {
    deliver(event: DeliveredEvent): void {
      switch (event.event) {
        case "admin_snapshot":
          handlers.onAdminSnapshot?.(event.data);
          break;
        case "revision":
          handlers.onRevision?.(event.data);
          break;
        case "tv_pinned":
          handlers.onTvPinned?.(event.data);
          break;
        case "tournament.completed":
          handlers.onCompleted?.(event.data);
          break;
        default:
          break;
      }
    },
    onError: handlers.onError,
    onState: handlers.onStateChange,
  };
}

const defaultSseDependencies: SseDependencies = {
  createEventSource(url: string): EventSourceLike {
    if (typeof EventSource === "undefined") {
      throw new Error("EventSource is unavailable in this environment");
    }
    const source = new EventSource(url, { withCredentials: true });
    return {
      get readyState(): number {
        return source.readyState;
      },
      addEventListener(type: string, listener: (event: MessageEvent) => void): void {
        source.addEventListener(type, listener as EventListener);
      },
      close(): void {
        source.close();
      },
    };
  },
  fetchJson(path: string): Promise<unknown> {
    return request<unknown>(path);
  },
  setTimeout(handler: () => void, delayMs: number): unknown {
    return globalThis.setTimeout(handler, delayMs);
  },
  clearTimeout(handle: unknown): void {
    globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>);
  },
};

export function createSseManager(deps: Partial<SseDependencies> = {}): SseManager {
  return new SseManager({ ...defaultSseDependencies, ...deps });
}

export class SseManager {
  private readonly deps: SseDependencies;
  private readonly streams = new Map<string, SharedStream>();

  constructor(deps: SseDependencies) {
    this.deps = deps;
  }

  private subscribe(
    config: StreamConfig,
    subscriber: StreamSubscriber,
  ): SseSubscription {
    let stream = this.streams.get(config.url);
    if (!stream) {
      stream = new SharedStream(config, this.deps);
      this.streams.set(config.url, stream);
    }
    stream.add(subscriber);
    let closed = false;
    return {
      get state(): ConnectionState {
        return stream!.currentState;
      },
      close: (): void => {
        if (closed) return;
        closed = true;
        stream!.remove(subscriber);
        if (stream!.currentState === "offline" && this.streams.get(config.url) === stream) {
          this.streams.delete(config.url);
        }
      },
    };
  }

  subscribeTournament(
    tournamentId: string,
    handlers: SseHandlers = {},
  ): SseSubscription {
    return this.subscribe(
      {
        kind: "tournament",
        url: `${tPath(tournamentId)}/events`,
        snapshotPath: `${tPath(tournamentId)}/snapshot`,
      },
      adaptHandlers(handlers),
    );
  }

  subscribeTv(handlers: SseHandlers = {}): SseSubscription {
    return this.subscribe(
      {
        kind: "tv",
        url: "/api/tv/events",
        snapshotPath: "/api/tv/snapshot",
      },
      adaptHandlers(handlers),
    );
  }

  subscribeAdmin(handlers: AdminSseHandlers = {}): SseSubscription {
    return this.subscribe(
      {
        kind: "admin",
        url: "/api/admin/events",
        snapshotPath: "/api/admin/tournaments",
      },
      adaptAdminHandlers(handlers),
    );
  }
}

/** Shared default manager used by the React surfaces. */
export const sseManager = createSseManager();

export function subscribeTournament(
  tournamentId: string,
  handlers: SseHandlers = {},
  manager: SseManager = sseManager,
): SseSubscription {
  return manager.subscribeTournament(tournamentId, handlers);
}

export function subscribeTv(
  handlers: SseHandlers = {},
  manager: SseManager = sseManager,
): SseSubscription {
  return manager.subscribeTv(handlers);
}

export function subscribeAdmin(
  handlers: AdminSseHandlers = {},
  manager: SseManager = sseManager,
): SseSubscription {
  return manager.subscribeAdmin(handlers);
}

/* ------------------------------------------------------------------ */
/* Grouped client (same functions, convenient for surfaces)            */
/* ------------------------------------------------------------------ */

export const api = {
  public: {
    health: getHealth,
    config: getConfig,
    configWithDemo: getConfigWithDemo,
    joinable: getJoinable,
    snapshot: getSnapshot,
    tvSnapshot: getTvSnapshot,
    session: getSession,
    sessionOrNull: getSessionOrNull,
    bootstrapSession,
  },
  participant: {
    join,
    leave,
    expireSession,
    reportMatch,
    cancelSubmit,
  },
  recovery: {
    redeem: redeemRecovery,
  },
  admin: {
    login: adminLogin,
    session: getAdminSession,
    logout: adminLogout,
    changePasscode: changeAdminPasscode,
    listTournaments,
    createTournament,
    getTournament,
    cloneTournament,
    updateTournament,
    deleteTournament,
    startTournament,
    concludeTournament,
    getAuditEvents,
    exportTournament,
    addParticipant,
    renameParticipant,
    dropParticipant,
    reenterParticipant,
    issueRecovery,
    revokeParticipantSessions,
    forgetParticipant,
    exportParticipant,
    resolveMatch,
    swapMatchSeats,
    swapRoundSeats,
    swapBye,
    counterCheckin,
    tallyRegulars,
    listRegulars,
    recordRegularAttendance,
    mergeRegulars,
    forgetRegular,
    exportRegulars,
    exportRegular,
    listPresets,
    createPreset,
    updatePreset,
    deletePreset,
    runPreset,
    pinTv,
    unpinTv,
    getSettings,
    patchSettings,
    joinQrUrl,
    eventJoinQrUrl,
    tvQrUrl,
  },
  demo: {
    unlock: demoUnlock,
    reset: demoReset,
    walkIn: demoWalkIn,
    simulateReports: demoSimulateReports,
    setPhoneSession: demoSetPhoneSession,
  },
  sse: {
    tournament: subscribeTournament,
    tv: subscribeTv,
    admin: subscribeAdmin,
  },
} as const;

export type { ApiErrorResponse };
