import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { api, ApiError, type ConnectionState } from "../api";
import type {
  AdminSettings,
  AuditEventView,
  MatchView,
  ParticipantView,
  PresetView,
  RecoveryView,
  RegularAliasView,
  ServerConfigResponse,
  SnapshotEnvelope,
  TournamentFormat,
  TournamentSnapshot,
  TournamentSummary,
} from "../contracts";
import { RecoveryQrModal } from "../components/QrSheetModal";
import { LocalQr } from "../components/LocalQr";
import { DemoPhoneDrawer } from "../components/DemoPhoneDrawer";
import { BracketStage, type BackplateId } from "./BracketStage";
import {
  WorkspacePlayers,
  WorkspacePresets,
  WorkspaceRegulars,
  WorkspaceStandings,
  formatLabel,
  messageFor,
  type RecoveryState,
} from "./AppWorkspaceViews";

/* ------------------------------------------------------------------ */
/* Types                                                              */
/* ------------------------------------------------------------------ */

export type WorkspaceView = "bracket" | "standings" | "players" | "presets" | "regulars";

export interface WorkspacePreviewData {
  authenticated?: boolean;
  tournaments: TournamentSummary[];
  selectedTournamentId?: string | null;
  /** Snapshot for the selected event. */
  snapshot?: TournamentSnapshot | null;
  /** Optional per-event snapshots for previews that switch events. */
  snapshots?: Record<string, TournamentSnapshot>;
  presets?: PresetView[];
  regulars?: RegularAliasView[];
  auditEvents?: AuditEventView[];
  settings?: AdminSettings | null;
  config?: ServerConfigResponse | null;
  initialView?: WorkspaceView;
  initialPresent?: boolean;
  initialQrOpen?: boolean;
  initialNewEventOpen?: boolean;
  initialInspectorMatchId?: string | null;
  initialRecovery?: RecoveryState | null;
  initialForgetAliasId?: string | null;
  initialTheme?: BackplateId;
  initialMenuOpen?: boolean;
  /** Demo fixture flag: renders the demo banner and demo controls. */
  demoMode?: boolean;
}

export interface AppWorkspaceProps {
  initialTournamentId?: string | null;
  initialUnlockPrompt?: boolean;
  /** Storybook / unit-test fixture: zero network calls, zero sockets. */
  previewData?: WorkspacePreviewData;
}

const THEMES: Array<{ id: BackplateId; label: string }> = [
  { id: "01-studio-paper", label: "Studio Paper" },
  { id: "02-spiderverse-tavern", label: "Tavern Dark" },
  { id: "03-comic-splash", label: "Comic Splash" },
];

const TAB_VIEWS: Array<{ id: WorkspaceView; label: string }> = [
  { id: "bracket", label: "Bracket" },
  { id: "standings", label: "Standings" },
  { id: "players", label: "Players" },
];

const DONE_STATUSES = new Set(["CONFIRMED", "BYE", "VOIDED"]);

/* ------------------------------------------------------------------ */
/* Small helpers                                                      */
/* ------------------------------------------------------------------ */

function slugify(value: string): string {
  const slug = value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return slug.length > 0 ? slug.slice(0, 48) : "event";
}

function downloadBlob(blob: Blob, filename: string): void {
  if (typeof document === "undefined") return;
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.rel = "noopener";
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1500);
}

function formatTimestamp(ms: number): string {
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "—";
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${date.getFullYear()}-${month}-${day} ${hours}:${minutes}`;
}

const SECRET_DETAIL_KEY = /token|hash|secret|passcode|cookie|code|name|email|phone|device|session|\bip\b/i;

function safeAuditDetail(detail: unknown): string {
  if (detail === null || detail === undefined) return "—";
  if (typeof detail !== "object" || Array.isArray(detail)) {
    return String(detail).slice(0, 120);
  }
  const parts: string[] = [];
  for (const [key, value] of Object.entries(detail as Record<string, unknown>)) {
    if (SECRET_DETAIL_KEY.test(key)) continue;
    if (value === null || value === undefined) continue;
    if (typeof value === "object") continue;
    parts.push(`${key}=${String(value).slice(0, 80)}`);
  }
  return parts.length > 0 ? parts.join(", ") : "—";
}

function summaryFromJoinable(event: {
  id: string;
  name: string;
  series_tag: string | null;
  state: TournamentSummary["state"];
  registration_open: boolean;
  participant_count: number;
}): TournamentSummary {
  return {
    id: event.id,
    name: event.name,
    series_tag: event.series_tag,
    format: "SWISS_TOP_CUT",
    state: event.state,
    registration_open: event.registration_open,
    round_count: 0,
    top_cut_size: null,
    current_round: 0,
    participant_count: event.participant_count,
    revision: 0,
    created_at: 0,
    started_at: null,
    completed_at: null,
    credential_purged_at: null,
    preset_id: null,
    seed: 0,
    tables_count: null,
    archived_at: null,
  };
}

function matchOutcomeLabel(match: MatchView): string {
  if (match.status === "PENDING_CONFIRM") return "PENDING CONFIRM";
  return match.status;
}

/* ------------------------------------------------------------------ */
/* Match Inspector                                                    */
/* ------------------------------------------------------------------ */

function MatchInspector({
  match,
  snapshot,
  preview,
  busy,
  onRefresh,
  onNotify,
  onClose,
}: {
  match: MatchView;
  snapshot: TournamentSnapshot;
  preview: boolean;
  busy: boolean;
  onRefresh: () => void | Promise<void>;
  onNotify: (message: string) => void;
  onClose: () => void;
}) {
  const [localBusy, setLocalBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [winnerId, setWinnerId] = useState("");
  const [reason, setReason] = useState("");
  const [swapA, setSwapA] = useState("");
  const [swapB, setSwapB] = useState("");
  const [byePlayerId, setByePlayerId] = useState("");
  const closeRef = useRef<HTMLButtonElement | null>(null);

  const tid = snapshot.tournament.id;
  const names = useMemo(
    () => new Map(snapshot.participants.map((participant) => [participant.id, participant.display_name])),
    [snapshot.participants],
  );
  const activeRound = snapshot.rounds.find((round) => round.status === "ACTIVE") ?? null;
  const activeParticipants = snapshot.participants.filter((participant) => participant.status === "ACTIVE");
  const openMatches = activeRound
    ? activeRound.matches.filter((item) => item.status === "OPEN" && item.seats.length === 2)
    : [];
  const openSeats = openMatches.flatMap((item) =>
    item.seats.map((seat) => ({ match: item, seat })),
  );
  const byeParticipantId =
    activeRound?.matches.find((item) => item.status === "BYE")?.seats[0]?.participant_id ?? null;
  const isCompleted = snapshot.tournament.state === "COMPLETED";
  const seats = [...match.seats].sort((a, b) => a.slot - b.slot);
  const canOverride =
    !isCompleted &&
    seats.length === 2 &&
    (match.status === "DISPUTED" ||
      match.status === "PENDING_CONFIRM" ||
      match.status === "OPEN");
  const working = busy || localBusy;

  useEffect(() => {
    closeRef.current?.focus();
  }, [match.id]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  async function run(action: () => Promise<void>, success: string): Promise<void> {
    if (preview) {
      onNotify("Preview mode — no match change was sent.");
      return;
    }
    setLocalBusy(true);
    setError(null);
    try {
      await action();
      onNotify(success);
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setLocalBusy(false);
    }
  }

  function handleOverride(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const trimmed = reason.trim();
    if (!winnerId || trimmed.length === 0) {
      setError("Pick a winner and a reason.");
      return;
    }
    void run(async () => {
      await api.admin.resolveMatch(tid, match.id, {
        winner_id: winnerId,
        reason: trimmed,
        expected_revision: snapshot.tournament.revision,
      });
      setWinnerId("");
      setReason("");
    }, "Match result overridden — reason recorded in the audit log.");
  }

  function handleMatchSwap(): void {
    void run(async () => {
      await api.admin.swapMatchSeats(tid, match.id);
    }, "Seats swapped on the open match.");
  }

  function handleRoundSwap(): void {
    if (!activeRound || !swapA || !swapB || swapA === swapB) return;
    const parseSeat = (raw: string): { match_id: string; slot: 0 | 1 } => {
      const [matchId, slotRaw] = raw.split("|");
      return { match_id: matchId ?? "", slot: (slotRaw === "1" ? 1 : 0) as 0 | 1 };
    };
    void run(async () => {
      await api.admin.swapRoundSeats(tid, activeRound.id, {
        seat_a: parseSeat(swapA),
        seat_b: parseSeat(swapB),
      });
      setSwapA("");
      setSwapB("");
    }, "Seats swapped between open matches.");
  }

  function handleBye(): void {
    if (!activeRound || !byePlayerId) return;
    void run(async () => {
      await api.admin.swapBye(tid, activeRound.id, byePlayerId);
      setByePlayerId("");
    }, "BYE updated for the next pairing.");
  }

  return (
    <>
      <div className="inspector-scrim" onClick={onClose} aria-hidden="true" />
      <div
        className="app-inspector"
        role="dialog"
        aria-label={`Match inspector — ${match.table_number !== null ? `Table ${match.table_number}` : `Match ${match.match_index + 1}`}`}
        data-testid="match-inspector"
      >
        <header className="inspector__head">
          <div>
            <p className="eyebrow">Match Inspector</p>
            <h2 className="inspector__title">
              {match.table_number !== null ? `TABLE ${match.table_number}` : match.status === "BYE" ? "BYE" : `MATCH ${match.match_index + 1}`}
            </h2>
          </div>
          <button ref={closeRef} type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </header>

        <div className="chip-row">
          <span
            className={
              match.status === "DISPUTED"
                ? "pill pill--disputed"
                : match.status === "OPEN"
                  ? "pill pill--live"
                  : match.status === "CONFIRMED"
                    ? "pill pill--live"
                    : "pill"
            }
          >
            {matchOutcomeLabel(match)}
          </span>
          <span className="pill pill--round">ROUND {match.round_number}</span>
          <span className="pill">{Math.min(match.submission_count, 2)}/2 REPORTS</span>
        </div>

        <div className="inspector__seats">
          {seats.map((seat) => {
            const name = names.get(seat.participant_id) ?? seat.participant_id;
            const winner = match.winner_id === seat.participant_id;
            return (
              <div
                key={`${seat.slot}:${seat.participant_id}`}
                className={"inspector__seat" + (winner ? " is-winner" : "")}
              >
                <span className="inspector__seat-name display-name">{name}</span>
                {winner ? <span className="pill pill--gold">WINNER</span> : null}
              </div>
            );
          })}
          {seats.length === 0 ? (
            <p className="regulars-note">Awaiting earlier results.</p>
          ) : null}
        </div>

        {match.status === "DISPUTED" ? (
          <p className="dispute-banner" role="alert">
            Result mismatch — pick the winner.
          </p>
        ) : null}
        {match.status === "PENDING_CONFIRM" ? (
          <p className="regulars-note">One report in — override to settle.</p>
        ) : null}

        {error ? (
          <p className="field-error" role="alert">
            {error}
          </p>
        ) : null}

        {canOverride ? (
          <form className="inspector__section" onSubmit={handleOverride}>
            <h3 className="eyebrow">Override Result</h3>
            <div className="field">
              <label htmlFor="inspector-winner">Winner</label>
              <select
                id="inspector-winner"
                value={winnerId}
                onChange={(event) => setWinnerId(event.target.value)}
              >
                <option value="">Pick the winner…</option>
                {seats.map((seat) => (
                  <option key={seat.participant_id} value={seat.participant_id}>
                    {names.get(seat.participant_id) ?? seat.participant_id}
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label htmlFor="inspector-reason">Reason (required)</label>
              <input
                id="inspector-reason"
                type="text"
                maxLength={200}
                value={reason}
                placeholder="Reason (required)"
                onChange={(event) => setReason(event.target.value)}
              />
            </div>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={working || !winnerId || reason.trim().length === 0}
            >
              Override Result
            </button>
          </form>
        ) : null}

        {match.status === "OPEN" ? (
          <section className="inspector__section" aria-label="Seat operations">
            <h3 className="eyebrow">Seats</h3>
            <button
              type="button"
              className="btn"
              disabled={working || isCompleted}
              onClick={handleMatchSwap}
            >
              Swap Seats in Match
            </button>
            {openSeats.length > 1 ? (
              <>
                <div className="field">
                  <label htmlFor="inspector-swap-a">Seat A</label>
                  <select
                    id="inspector-swap-a"
                    value={swapA}
                    onChange={(event) => setSwapA(event.target.value)}
                  >
                    <option value="">Pick a player…</option>
                    {openSeats.map(({ match: item, seat }) => {
                      const value = `${item.id}|${seat.slot}`;
                      return (
                        <option key={value} value={value}>
                          {names.get(seat.participant_id) ?? seat.participant_id} — Table{" "}
                          {item.table_number ?? "?"}
                        </option>
                      );
                    })}
                  </select>
                </div>
                <div className="field">
                  <label htmlFor="inspector-swap-b">Seat B</label>
                  <select
                    id="inspector-swap-b"
                    value={swapB}
                    onChange={(event) => setSwapB(event.target.value)}
                  >
                    <option value="">Pick another player…</option>
                    {openSeats.map(({ match: item, seat }) => {
                      const value = `${item.id}|${seat.slot}`;
                      return (
                        <option key={value} value={value}>
                          {names.get(seat.participant_id) ?? seat.participant_id} — Table{" "}
                          {item.table_number ?? "?"}
                        </option>
                      );
                    })}
                  </select>
                </div>
                <button
                  type="button"
                  className="btn"
                  disabled={working || isCompleted || !swapA || !swapB || swapA === swapB}
                  onClick={handleRoundSwap}
                >
                  Swap Seats
                </button>
              </>
            ) : null}
          </section>
        ) : null}

        {activeRound && !isCompleted ? (
          <section className="inspector__section" aria-label="Assign or swap BYE">
            <h3 className="eyebrow">Assign / Swap BYE</h3>
            <div className="field">
              <label htmlFor="inspector-bye">Player</label>
              <select
                id="inspector-bye"
                value={byePlayerId}
                onChange={(event) => setByePlayerId(event.target.value)}
              >
                <option value="">Pick a player…</option>
                {activeParticipants
                  .filter((participant) => participant.id !== byeParticipantId)
                  .map((participant) => (
                    <option key={participant.id} value={participant.id}>
                      {participant.display_name}
                    </option>
                  ))}
              </select>
            </div>
            <button
              type="button"
              className="btn"
              disabled={working || !byePlayerId}
              onClick={handleBye}
            >
              Assign / Swap BYE
            </button>
            {byeParticipantId ? (
              <p className="regulars-note">
                BYE: {names.get(byeParticipantId) ?? byeParticipantId}
              </p>
            ) : null}
          </section>
        ) : null}

        {isCompleted ? (
          <p className="regulars-note">Completed — results locked.</p>
        ) : null}
      </div>
    </>
  );
}

/* ------------------------------------------------------------------ */
/* AppWorkspace                                                       */
/* ------------------------------------------------------------------ */

export function AppWorkspace({
  initialTournamentId = null,
  initialUnlockPrompt = false,
  previewData,
}: AppWorkspaceProps) {
  const preview = previewData !== undefined;
  const initialSelected = preview
    ? previewData.selectedTournamentId ??
      initialTournamentId ??
      previewData.tournaments[0]?.id ??
      null
    : initialTournamentId;
  const initialSnapshot = preview
    ? previewData.snapshots?.[initialSelected ?? ""] ?? previewData.snapshot ?? null
    : null;

  const [authenticated, setAuthenticated] = useState<boolean>(() =>
    preview ? previewData.authenticated ?? true : false,
  );
  const [checkingSession, setCheckingSession] = useState<boolean>(() => !preview);
  const [events, setEvents] = useState<TournamentSummary[]>(() => previewData?.tournaments ?? []);
  const [presets, setPresets] = useState<PresetView[]>(() => previewData?.presets ?? []);
  const [regulars, setRegulars] = useState<RegularAliasView[]>(() => previewData?.regulars ?? []);
  const [settings, setSettings] = useState<AdminSettings | null>(() => previewData?.settings ?? null);
  const [config, setConfig] = useState<ServerConfigResponse | null>(() => previewData?.config ?? null);
  const [selectedId, setSelectedId] = useState<string | null>(initialSelected);
  const [envelope, setEnvelope] = useState<SnapshotEnvelope | null>(() =>
    initialSnapshot
      ? {
          tournament_id: initialSnapshot.tournament.id,
          revision: initialSnapshot.tournament.revision,
          snapshot: initialSnapshot,
          me: null,
        }
      : null,
  );
  const [conn, setConn] = useState<ConnectionState>(() => (preview ? "live" : "offline"));
  const [view, setView] = useState<WorkspaceView>(() => previewData?.initialView ?? "bracket");
  const [present, setPresent] = useState<boolean>(() => previewData?.initialPresent ?? false);
  const [railOpen, setRailOpen] = useState(false);
  const [theme, setTheme] = useState<BackplateId>(() => previewData?.initialTheme ?? "01-studio-paper");
  const [menuOpen, setMenuOpen] = useState<boolean>(() => previewData?.initialMenuOpen ?? false);
  const [qrOpen, setQrOpen] = useState<boolean>(() => previewData?.initialQrOpen ?? false);
  const [unlockOpen, setUnlockOpen] = useState<boolean>(() => initialUnlockPrompt);
  const [newEventOpen, setNewEventOpen] = useState<boolean>(() => previewData?.initialNewEventOpen ?? false);
  const [inspectorMatchId, setInspectorMatchId] = useState<string | null>(
    () => previewData?.initialInspectorMatchId ?? null,
  );
  const [recovery, setRecovery] = useState<RecoveryState | null>(
    () => previewData?.initialRecovery ?? null,
  );
  const [auditOpen, setAuditOpen] = useState(false);
  const [auditEvents, setAuditEvents] = useState<AuditEventView[]>(() => previewData?.auditEvents ?? []);
  const [auditError, setAuditError] = useState<string | null>(null);
  const [toast, setToast] = useState("");
  const [dataError, setDataError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [demoMode, setDemoMode] = useState<boolean>(() =>
    preview ? previewData.demoMode === true : false,
  );
  const [phoneOpen, setPhoneOpen] = useState(false);
  const [phoneResetCounter, setPhoneResetCounter] = useState(0);
  const [forgetAliasId] = useState<string | null>(
    () => previewData?.initialForgetAliasId ?? null,
  );

  /* Unlock / passcode state */
  const [passcode, setPasscode] = useState("");
  const [loginError, setLoginError] = useState<string | null>(null);
  const [loginBusy, setLoginBusy] = useState(false);

  /* New event state */
  const [neName, setNeName] = useState("");
  const [neSeries, setNeSeries] = useState("");
  const [neFormat, setNeFormat] = useState<TournamentFormat>("SWISS_TOP_CUT");
  const [neRounds, setNeRounds] = useState("3");
  const [neTopCut, setNeTopCut] = useState("4");
  const [neError, setNeError] = useState<string | null>(null);

  /* Run Again / conclude / rename / counter modal state */
  const [runAgainTarget, setRunAgainTarget] = useState<TournamentSummary | null>(null);
  const [concludeOpen, setConcludeOpen] = useState(false);
  const [concludeForce, setConcludeForce] = useState(false);
  const [renameTarget, setRenameTarget] = useState<ParticipantView | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [counterOpen, setCounterOpen] = useState(false);
  const [counterName, setCounterName] = useState("");
  const [modalBusy, setModalBusy] = useState(false);
  const [modalError, setModalError] = useState<string | null>(null);

  const menuRef = useRef<HTMLDivElement | null>(null);
  const toastTimer = useRef<number | null>(null);
  /* Demo mode: remember an explicit Lock so auto-unlock never fights the user. */
  const userLockedRef = useRef(false);
  const autoUnlockAttemptedRef = useRef(false);

  const notify = useCallback((message: string) => setToast(message), []);

  useEffect(() => {
    if (!toast) return;
    if (toastTimer.current) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(""), 4500);
    return () => {
      if (toastTimer.current) window.clearTimeout(toastTimer.current);
    };
  }, [toast]);

  const snapshot = envelope?.snapshot ?? null;
  const tournamentView = snapshot?.tournament ?? null;
  const selectedEvent = events.find((event) => event.id === selectedId) ?? null;
  const activeTitle = tournamentView?.name ?? selectedEvent?.name ?? "HOMEBRACKET";
  const activeFormat = tournamentView?.format ?? selectedEvent?.format ?? null;
  const activeState = tournamentView?.state ?? selectedEvent?.state ?? null;
  const activeRound = tournamentView?.current_round ?? selectedEvent?.current_round ?? 0;
  const activeRoundCount = tournamentView?.round_count ?? selectedEvent?.round_count ?? 0;

  /* The live phone preview is only offered for events still on the clock. */
  useEffect(() => {
    if (phoneOpen && activeState === "COMPLETED") setPhoneOpen(false);
  }, [phoneOpen, activeState]);

  /* ---------------- Data loading (never runs in preview) ---------------- */

  const loadLists = useCallback(async (): Promise<boolean> => {
    if (preview) return false;
    try {
      const [list, presetList, regularList, nextSettings, nextConfigResult] = await Promise.all([
        api.admin.listTournaments(),
        api.admin.listPresets(),
        api.admin.listRegulars(),
        api.admin.getSettings(),
        api.public.configWithDemo(),
      ]);
      setEvents(list.tournaments);
      setPresets(presetList.presets);
      setRegulars(regularList.aliases);
      setSettings(nextSettings);
      setConfig(nextConfigResult.config);
      setDemoMode(nextConfigResult.demoMode);
      setSelectedId((previous) => {
        if (previous && list.tournaments.some((event) => event.id === previous)) return previous;
        const pinned = nextSettings.tv_pinned_tournament_id;
        if (pinned && list.tournaments.some((event) => event.id === pinned)) return pinned;
        return list.tournaments[0]?.id ?? previous;
      });
      setDataError(null);
      return true;
    } catch (error) {
      setDataError(messageFor(error));
      return false;
    }
  }, [preview]);

  const loadPublic = useCallback(async (): Promise<void> => {
    if (preview) return;
    try {
      const [joinable, nextConfigResult] = await Promise.all([
        api.public.joinable(),
        api.public.configWithDemo(),
      ]);
      const mapped = joinable.events.map(summaryFromJoinable);
      setEvents(mapped);
      setConfig(nextConfigResult.config);
      setDemoMode(nextConfigResult.demoMode);
      setSelectedId((previous) => {
        if (previous && mapped.some((event) => event.id === previous)) return previous;
        return (
          mapped.find((event) => event.state === "IN_PROGRESS")?.id ??
          mapped[0]?.id ??
          previous
        );
      });
      setDataError(null);
    } catch (error) {
      setDataError(messageFor(error));
    }
  }, [preview]);

  const refreshAll = useCallback(async (): Promise<void> => {
    if (preview) return;
    await loadLists();
    if (selectedId) {
      try {
        const next = await api.public.snapshot(selectedId);
        setEnvelope((previous) => {
          if (!next.snapshot) return next;
          if (
            previous &&
            previous.tournament_id === next.tournament_id &&
            next.revision < previous.revision
          ) {
            return previous;
          }
          return next;
        });
      } catch (error) {
        setDataError(messageFor(error));
      }
    }
  }, [preview, loadLists, selectedId]);

  /* Keep the admin stream's refresh callback fresh without resubscribing the
     stream every time the selection changes: reopening /api/admin/events while
     a demo reset swaps the admin cookie races the swap and logs a 401. */
  const refreshAllRef = useRef(refreshAll);
  useEffect(() => {
    refreshAllRef.current = refreshAll;
  }, [refreshAll]);

  /* Session check on mount. */
  useEffect(() => {
    if (preview) return;
    let cancelled = false;
    setCheckingSession(true);
    (async () => {
      try {
        const session = await api.admin.session();
        if (cancelled) return;
        setAuthenticated(session.authenticated);
        if (session.authenticated && initialUnlockPrompt) setUnlockOpen(false);
      } catch (error) {
        if (cancelled) return;
        if (error instanceof ApiError && (error.status === 401 || error.status === 403)) {
          setAuthenticated(false);
        } else {
          setAuthenticated(false);
          setDataError(
            "Could not reach the organizer service on this machine. Check that HomeBracket is running, then retry.",
          );
        }
      } finally {
        if (!cancelled) setCheckingSession(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [preview, initialUnlockPrompt]);

  /* Load lists (organizer) or public joinable events (spectator). */
  useEffect(() => {
    if (preview) return;
    if (authenticated) {
      void loadLists();
    } else {
      setPresets([]);
      setRegulars([]);
      setSettings(null);
      void loadPublic();
    }
  }, [preview, authenticated, loadLists, loadPublic]);

  /* Demo-mode probe: the server advertises demo mode only through a response
     header on GET /api/config. */
  useEffect(() => {
    if (preview) return;
    let cancelled = false;
    void api.public
      .configWithDemo()
      .then((result) => {
        if (cancelled) return;
        setConfig(result.config);
        setDemoMode(result.demoMode);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [preview]);

  /* Zero-friction demo entry: unlock the organizer once on initial load in
     demo mode unless the visitor explicitly clicked Lock. */
  useEffect(() => {
    if (preview || !demoMode || authenticated || checkingSession) return;
    if (userLockedRef.current || autoUnlockAttemptedRef.current) return;
    autoUnlockAttemptedRef.current = true;
    let cancelled = false;
    (async () => {
      try {
        const session = await api.demo.unlock();
        if (cancelled) return;
        if (session.authenticated) {
          setAuthenticated(true);
          setDataError(null);
        }
      } catch {
        /* Stay in spectator mode; the demo banner offers a 1-click retry. */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [preview, demoMode, authenticated, checkingSession]);

  /* Preview: pick the fixture snapshot for the selected event. */
  useEffect(() => {
    if (!preview) return;
    const next = previewData.snapshots?.[selectedId ?? ""] ?? previewData.snapshot ?? null;
    setEnvelope(
      next
        ? {
            tournament_id: next.tournament.id,
            revision: next.tournament.revision,
            snapshot: next,
            me: null,
          }
        : null,
    );
    setConn("live");
  }, [preview, previewData, selectedId]);

  /* Live bracket stream for the selected event. */
  useEffect(() => {
    if (preview || !selectedId) return;
    let cancelled = false;
    const apply = (next: SnapshotEnvelope) => {
      if (cancelled) return;
      setEnvelope((previous) => {
        if (!next.snapshot) return next;
        if (
          previous &&
          previous.tournament_id === next.tournament_id &&
          next.revision < previous.revision
        ) {
          return previous;
        }
        return next;
      });
    };
    const refresh = () => {
      void api.public
        .snapshot(selectedId)
        .then(apply)
        .catch(() => undefined);
    };
    refresh();
    if (typeof EventSource === "undefined") {
      setConn("live");
      return () => {
        cancelled = true;
      };
    }
    const subscription = api.sse.tournament(selectedId, {
      onSnapshot: apply,
      onRevision: () => refresh(),
      onCompleted: () => refresh(),
      onStateChange: (state) => {
        if (!cancelled) setConn(state);
      },
    });
    return () => {
      cancelled = true;
      subscription.close();
    };
  }, [preview, selectedId]);

  /* Admin SSE keeps the rail and regulars tally fresh. */
  useEffect(() => {
    if (preview || !authenticated) return;
    if (typeof EventSource === "undefined") return;
    let timer: number | null = null;
    const schedule = () => {
      if (timer) return;
      timer = window.setTimeout(() => {
        timer = null;
        void refreshAllRef.current();
      }, 300);
    };
    const subscription = api.sse.admin({
      onAdminSnapshot: (next) => setEvents(next.tournaments),
      onRevision: schedule,
      onCompleted: schedule,
      onTvPinned: (event) =>
        setSettings((previous) =>
          previous ? { ...previous, tv_pinned_tournament_id: event.tournament_id } : previous,
        ),
      onError: () => undefined,
    });
    return () => {
      if (timer) window.clearTimeout(timer);
      subscription.close();
    };
  }, [preview, authenticated]);

  /* Close the event menu on outside click. */
  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (menuRef.current && event.target instanceof Node && menuRef.current.contains(event.target)) {
        return;
      }
      setMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [menuOpen]);

  /* Escape handling: modals first, then Present Mode, then the inspector. */
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (menuOpen) {
        setMenuOpen(false);
        return;
      }
      if (qrOpen) {
        setQrOpen(false);
        return;
      }
      if (newEventOpen) {
        setNewEventOpen(false);
        return;
      }
      if (unlockOpen) {
        setUnlockOpen(false);
        return;
      }
      if (runAgainTarget) {
        setRunAgainTarget(null);
        return;
      }
      if (concludeOpen) {
        setConcludeOpen(false);
        return;
      }
      if (auditOpen) {
        setAuditOpen(false);
        return;
      }
      if (renameTarget) {
        setRenameTarget(null);
        return;
      }
      if (counterOpen) {
        setCounterOpen(false);
        return;
      }
      if (phoneOpen && demoMode) {
        setPhoneOpen(false);
        return;
      }
      if (present && !recovery) {
        setPresent(false);
        return;
      }
      if (inspectorMatchId) setInspectorMatchId(null);
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [
    menuOpen,
    qrOpen,
    newEventOpen,
    unlockOpen,
    runAgainTarget,
    concludeOpen,
    auditOpen,
    renameTarget,
    counterOpen,
    present,
    inspectorMatchId,
    recovery,
    phoneOpen,
    demoMode,
  ]);

  /* ---------------- Derived data ---------------- */

  const liveEvents = events
    .filter((event) => event.state === "IN_PROGRESS")
    .sort((a, b) => b.created_at - a.created_at);
  const registeringEvents = events
    .filter((event) => event.state === "LOBBY")
    .sort((a, b) => b.created_at - a.created_at);
  const pastEvents = events
    .filter((event) => event.state === "COMPLETED")
    .sort((a, b) => (b.completed_at ?? b.created_at) - (a.completed_at ?? a.created_at));

  const allMatches = useMemo(
    () => (snapshot?.rounds ?? []).flatMap((round) => round.matches),
    [snapshot],
  );
  const disputedMatches = allMatches.filter((match) => match.status === "DISPUTED");
  const inspectorMatch =
    inspectorMatchId !== null ? allMatches.find((match) => match.id === inspectorMatchId) ?? null : null;
  const unresolvedCount = allMatches.filter((match) => !DONE_STATUSES.has(match.status)).length;
  const playerCount = snapshot?.participants.length ?? selectedEvent?.participant_count ?? 0;

  const showDemoBanner = demoMode && !present;
  const phoneDrawerOpen =
    showDemoBanner && phoneOpen && selectedId !== null && activeState !== "COMPLETED";

  /* ---------------- Actions ---------------- */

  async function handleUnlock(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (!passcode.trim()) {
      setLoginError("Enter the organizer passcode.");
      return;
    }
    if (preview) {
      setAuthenticated(true);
      setUnlockOpen(false);
      setPasscode("");
      return;
    }
    setLoginBusy(true);
    setLoginError(null);
    try {
      const session = await api.admin.login(passcode);
      if (session.authenticated) {
        setAuthenticated(true);
        setUnlockOpen(false);
        setPasscode("");
        setLoginError(null);
        setDataError(null);
      } else {
        setLoginError("That passcode didn't work. Check it and try again.");
      }
    } catch (error) {
      if (error instanceof ApiError) {
        if (error.status === 429 || error.code === "RATE_LIMITED") {
          setLoginError(
            "Too many failed attempts — the organizer login is locked for a short cool-down. Wait 30 seconds, then try again.",
          );
        } else if (error.status === 401 || error.code === "INVALID_PASSCODE") {
          setLoginError("That passcode didn't work. Check it and try again.");
        } else {
          setLoginError(error.message);
        }
      } else {
        setLoginError(
          "Could not reach the organizer service. Check that HomeBracket is running, then try again.",
        );
      }
    } finally {
      setLoginBusy(false);
    }
  }

  async function handleLock(): Promise<void> {
    userLockedRef.current = true;
    if (preview) {
      setAuthenticated(false);
      return;
    }
    try {
      await api.admin.logout();
    } catch {
      /* the lock is local either way */
    }
    setAuthenticated(false);
    setPasscode("");
    setLoginError(null);
    setPresets([]);
    setRegulars([]);
    setSettings(null);
    setMenuOpen(false);
    setAuditOpen(false);
    setInspectorMatchId(null);
    setPresent(false);
    if (view === "presets" || view === "regulars") setView("bracket");
    setDataError(null);
  }

  /* ---------------- Demo mode actions ---------------- */

  async function handleDemoUnlock(): Promise<void> {
    if (!demoMode) return;
    if (preview) {
      setAuthenticated(true);
      setUnlockOpen(false);
      setPasscode("");
      setLoginError(null);
      return;
    }
    setLoginBusy(true);
    setLoginError(null);
    try {
      const session = await api.demo.unlock();
      if (session.authenticated) {
        userLockedRef.current = false;
        setAuthenticated(true);
        setUnlockOpen(false);
        setPasscode("");
        setLoginError(null);
        setDataError(null);
      } else {
        setLoginError("Demo organizer unlock did not stick — try again.");
      }
    } catch (error) {
      if (error instanceof ApiError) {
        setLoginError(error.message);
      } else {
        setLoginError(
          "Could not reach the demo service. Check that HomeBracket is running, then try again.",
        );
      }
    } finally {
      setLoginBusy(false);
    }
  }

  async function handleDemoWalkIn(): Promise<void> {
    if (!selectedId || !demoMode) return;
    if (preview) {
      notify("Preview mode — no walk-in was sent.");
      return;
    }
    setBusy(true);
    try {
      const result = await api.demo.walkIn(selectedId);
      notify(`${result.participant.display_name} walked in — ready for Round 1.`);
      await refreshAll();
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleDemoSimulateReports(): Promise<void> {
    if (!selectedId || !demoMode) return;
    if (preview) {
      notify("Preview mode — no simulated reports were sent.");
      return;
    }
    setBusy(true);
    try {
      const result = await api.demo.simulateReports(selectedId);
      notify(result.summary.length > 0 ? result.summary : "Simulated player reports are in.");
      await refreshAll();
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleDemoReset(): Promise<void> {
    if (!demoMode) return;
    if (preview) {
      notify("Preview mode — no demo reset was sent.");
      return;
    }
    const prevState = activeState;
    const wasAuthenticated = authenticated;
    const prevSelectedId = selectedId;
    const prevEnvelope = envelope;
    let resetDone = false;
    setBusy(true);
    try {
      /* Close the live stream and phone preview for the old event BEFORE the
         server swaps the seeded IDs out from under them. */
      setSelectedId(null);
      setEnvelope(null);
      const result = await api.demo.reset();
      resetDone = true;
      setInspectorMatchId(null);
      setMenuOpen(false);
      setAuditOpen(false);
      setConcludeOpen(false);
      setRunAgainTarget(null);
      setCounterOpen(false);
      setRenameTarget(null);
      setRecovery(null);
      setNewEventOpen(false);

      const target =
        prevState === "LOBBY"
          ? result.lobby_id
          : prevState === "IN_PROGRESS"
            ? result.live_id
            : prevState === "COMPLETED"
              ? result.past_id
              : result.live_id || result.lobby_id || result.past_id;

      /* Reset reissues the organizer cookie; unlock again only if the admin
         list load still fails after the swap. */
      if (wasAuthenticated) {
        if (!(await loadLists())) {
          try {
            const session = await api.demo.unlock();
            if (session.authenticated) {
              await loadLists();
            } else {
              setAuthenticated(false);
            }
          } catch {
            setAuthenticated(false);
          }
        }
      } else {
        await loadPublic();
      }
      /* Switch the event and remount the phone preview in one commit. */
      setSelectedId(target);
      setPhoneResetCounter((count) => count + 1);
      if (target) {
        try {
          const next = await api.public.snapshot(target);
          setEnvelope(next);
        } catch (error) {
          setDataError(messageFor(error));
        }
      }
      notify("Demo data reset — the seeded events are back.");
    } catch (error) {
      /* The reset never swapped IDs, so put the still-valid selection back. */
      if (!resetDone) {
        setSelectedId(prevSelectedId);
        setEnvelope(prevEnvelope);
      }
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleStartTournament(): Promise<void> {
    if (!selectedId) return;
    if (!authenticated) {
      setUnlockOpen(true);
      return;
    }
    if (preview) {
      notify("Preview mode — Start Round 1 is not sent.");
      return;
    }
    setBusy(true);
    try {
      await api.admin.startTournament(selectedId, {});
      notify("Shuffled — Round 1 is live. Every phone just got its table and opponent.");
      await refreshAll();
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleCreateEvent(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const name = neName.trim();
    if (!name) {
      setNeError("Name the event first.");
      return;
    }
    if (!authenticated) {
      setUnlockOpen(true);
      return;
    }
    if (preview) {
      notify("Preview mode — no event was created.");
      return;
    }
    setBusy(true);
    setNeError(null);
    try {
      const roundCount = Math.min(16, Math.max(1, Number(neRounds) || 3));
      const cutValue = Number(neTopCut);
      const topCut = cutValue === 2 || cutValue === 4 || cutValue === 8 ? cutValue : 0;
      const created = await api.admin.createTournament({
        name,
        format: neFormat,
        open_registration: true,
        ...(neSeries.trim() ? { series_tag: neSeries.trim() } : {}),
        ...(neFormat === "SWISS_TOP_CUT"
          ? { round_count: roundCount, top_cut_size: topCut }
          : {}),
      });
      await loadLists();
      setSelectedId(created.tournament.id);
      setView("bracket");
      setNewEventOpen(false);
      setNeName("");
      setNeSeries("");
      setNeRounds("3");
      setNeTopCut("4");
      notify(`${created.tournament.name} created — fresh roster, ready in the lobby.`);
    } catch (error) {
      setNeError(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleRunAgain(target: TournamentSummary): Promise<void> {
    if (preview) {
      notify("Preview mode — Run Again is not sent.");
      setRunAgainTarget(null);
      return;
    }
    setBusy(true);
    try {
      // The server clone copies format, rounds, top cut, tables_count, series
      // tag and preset link — and starts a clean LOBBY with zero credentials.
      const created = await api.admin.cloneTournament(target.id);
      await loadLists();
      setSelectedId(created.tournament.id);
      setView("bracket");
      setRunAgainTarget(null);
      notify(
        `Run Again — ${created.tournament.name} starts with an empty roster and fresh credentials. Nothing about people, sessions, or results carried over.`,
      );
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleExport(format: "json" | "csv"): Promise<void> {
    if (!selectedEvent && !tournamentView) return;
    const id = tournamentView?.id ?? selectedEvent?.id ?? "";
    const name = tournamentView?.name ?? selectedEvent?.name ?? "event";
    if (!id) return;
    if (!authenticated) {
      setUnlockOpen(true);
      return;
    }
    if (preview) {
      notify(`Preview mode — no ${format.toUpperCase()} export was requested.`);
      return;
    }
    setBusy(true);
    try {
      const blob = await api.admin.exportTournament(id, format);
      downloadBlob(blob, `${slugify(name)}-${id}.${format}`);
      notify(`Exported ${name} as ${format.toUpperCase()} — pseudonymous results only.`);
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleConclude(): Promise<void> {
    if (!selectedId) return;
    if (preview) {
      notify("Preview mode — conclude is not sent.");
      setConcludeOpen(false);
      return;
    }
    setBusy(true);
    try {
      const force = unresolvedCount > 0;
      await api.admin.concludeTournament(selectedId, force ? { force: true } : {});
      setConcludeOpen(false);
      setConcludeForce(false);
      notify("Event concluded — participant sessions and recovery tokens are purged.");
      await refreshAll();
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function openAudit(): Promise<void> {
    if (!selectedId) return;
    if (!authenticated) {
      setUnlockOpen(true);
      return;
    }
    setAuditOpen(true);
    setAuditError(null);
    if (preview) return;
    try {
      const result = await api.admin.getAuditEvents(selectedId, { limit: 100 });
      setAuditEvents(result.events.filter((event) => event.tournament_id === selectedId));
    } catch (error) {
      setAuditError(messageFor(error));
    }
  }

  async function handleParticipantRecovery(participant: ParticipantView): Promise<void> {
    if (!selectedId) return;
    if (preview) {
      notify("Preview mode — no recovery QR was minted.");
      return;
    }
    setBusy(true);
    try {
      const issued = await api.admin.issueRecovery(selectedId, participant.id);
      setRecovery({
        recovery: issued.recovery,
        participantName: participant.display_name,
        participantId: participant.id,
      });
      notify(`Recovery QR minted for ${participant.display_name} — 5 minutes, one use.`);
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleParticipantDrop(participant: ParticipantView): Promise<void> {
    if (!selectedId) return;
    if (preview) {
      notify("Preview mode — no drop was sent.");
      return;
    }
    setBusy(true);
    try {
      await api.admin.dropParticipant(selectedId, participant.id);
      notify(
        `${participant.display_name} dropped — sessions revoked and unconfirmed matches forfeited.`,
      );
      await refreshAll();
    } catch (error) {
      notify(messageFor(error));
    } finally {
      setBusy(false);
    }
  }

  async function handleMintReplacement(): Promise<void> {
    if (!selectedId || !recovery?.participantId) return;
    if (preview) {
      notify("Preview mode — no replacement QR was minted.");
      return;
    }
    try {
      const issued = await api.admin.issueRecovery(selectedId, recovery.participantId);
      setRecovery({
        recovery: issued.recovery,
        participantName: recovery.participantName,
        participantId: recovery.participantId,
      });
      notify("Replacement recovery QR minted — any earlier code is revoked.");
    } catch (error) {
      notify(messageFor(error));
    }
  }

  function handleRenameSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (!selectedId || !renameTarget) return;
    const draft = renameDraft.trim();
    if (!draft) {
      setModalError("Enter a display name before saving.");
      return;
    }
    if (preview) {
      notify("Preview mode — no rename was sent.");
      setRenameTarget(null);
      return;
    }
    setModalBusy(true);
    setModalError(null);
    void api.admin
      .renameParticipant(selectedId, renameTarget.id, draft)
      .then(async () => {
        notify("Display name updated — the rename is audited.");
        setRenameTarget(null);
        await refreshAll();
      })
      .catch((error) => setModalError(messageFor(error)))
      .finally(() => setModalBusy(false));
  }

  async function handleCounterSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (!selectedId) return;
    const name = counterName.trim();
    if (!name) {
      setModalError("Enter the player's display name.");
      return;
    }
    if (preview) {
      notify("Preview mode — no counter check-in was sent.");
      setCounterOpen(false);
      return;
    }
    setModalBusy(true);
    setModalError(null);
    try {
      const result = await api.admin.counterCheckin(selectedId, name, true);
      setCounterName("");
      setCounterOpen(false);
      setRecovery({
        recovery: result.recovery,
        participantName: result.participant.display_name,
        participantId: result.participant.id,
      });
      notify(
        `Pass minted for ${result.participant.display_name} — the QR is valid for 5 minutes and works once.`,
      );
      await refreshAll();
    } catch (error) {
      setModalError(messageFor(error));
    } finally {
      setModalBusy(false);
    }
  }

  function selectEvent(id: string): void {
    setSelectedId(id);
    setEnvelope((previous) =>
      previous && previous.tournament_id === id ? previous : null,
    );
    setInspectorMatchId(null);
    setMenuOpen(false);
    setRailOpen(false);
    if (view === "presets" || view === "regulars") setView("bracket");
  }

  function openPresenter(): void {
    setView("bracket");
    setInspectorMatchId(null);
    setMenuOpen(false);
    setPresent(true);
  }

  function handleTabKeys(event: ReactKeyboardEvent<HTMLDivElement>): void {
    const currentIndex = TAB_VIEWS.findIndex((tab) => tab.id === view);
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") nextIndex = (Math.max(currentIndex, -1) + 1) % TAB_VIEWS.length;
    else if (event.key === "ArrowLeft") {
      nextIndex = (Math.max(currentIndex, 0) - 1 + TAB_VIEWS.length) % TAB_VIEWS.length;
    } else if (event.key === "Home") nextIndex = 0;
    else if (event.key === "End") nextIndex = TAB_VIEWS.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    setView(TAB_VIEWS[nextIndex]!.id);
    const node = event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[nextIndex];
    node?.focus();
  }

  /* ---------------- Render helpers ---------------- */

  function renderStageView(): ReactNode {
    if (view === "standings") {
      return (
        <WorkspaceStandings
          standings={snapshot?.standings ?? []}
          completed={activeState === "COMPLETED"}
        />
      );
    }
    if (view === "players") {
      return (
        <WorkspacePlayers
          tournament={
            selectedEvent ??
            (tournamentView
              ? {
                  id: tournamentView.id,
                  name: tournamentView.name,
                  series_tag: tournamentView.series_tag,
                  format: tournamentView.format,
                  state: tournamentView.state,
                  registration_open: tournamentView.registration_open,
                  round_count: tournamentView.round_count,
                  top_cut_size: tournamentView.top_cut_size,
                  current_round: tournamentView.current_round,
                  participant_count: playerCount,
                  revision: tournamentView.revision,
                  created_at: tournamentView.created_at,
                  started_at: tournamentView.started_at,
                  completed_at: tournamentView.completed_at,
                  credential_purged_at: tournamentView.credential_purged_at,
                  preset_id: null,
                  seed: 0,
                  tables_count: null,
                  archived_at: null,
                }
              : null)
          }
          snapshot={snapshot}
          preview={preview}
          authenticated={authenticated}
          onNotify={notify}
          onRefresh={refreshAll}
          onRecovery={setRecovery}
        />
      );
    }
    if (view === "presets") {
      return (
        <WorkspacePresets
          presets={presets}
          preview={preview}
          authenticated={authenticated}
          onNotify={notify}
          onRefresh={refreshAll}
          onLaunched={(created) => {
            setSelectedId(created.id);
            setView("bracket");
          }}
          onUnlock={() => setUnlockOpen(true)}
        />
      );
    }
    if (view === "regulars") {
      return (
        <WorkspaceRegulars
          tournaments={events}
          regulars={regulars}
          settings={settings}
          preview={preview}
          authenticated={authenticated}
          initialForgetAliasId={forgetAliasId}
          onNotify={notify}
          onRefresh={refreshAll}
          onRecovery={setRecovery}
        />
      );
    }

    if (!selectedId) {
      return (
        <div className="workspace-empty workspace-empty--stage" role="status">
          <span className="eyebrow">HomeBracket</span>
          <h2 className="workspace-view__title">No event on the stage</h2>
          <p className="pass-hint">
            Pick an event from the left rail, or create a fresh one to open registration.
          </p>
          <div className="export-bar">
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => {
                if (!authenticated) setUnlockOpen(true);
                else setNewEventOpen(true);
              }}
            >
              + NEW EVENT
            </button>
            {!authenticated ? (
              <button type="button" className="btn" onClick={() => setUnlockOpen(true)}>
                Unlock Organizer
              </button>
            ) : null}
          </div>
        </div>
      );
    }

    const stageOrganizer = authenticated && !present;
    return (
      <div className="stage-holder">
        <BracketStage
          mode="stage"
          tournamentId={selectedId}
          controlledSnapshot={snapshot}
          connectionState={conn}
          hideChrome
          hideMasthead={!present}
          embedded
          organizer={stageOrganizer}
          busy={busy}
          initialBackplate={theme}
          initialOpenMatchId={null}
          onStartRound={() => void handleStartTournament()}
          onRenameParticipant={(participant) => {
            setRenameTarget(participant);
            setRenameDraft(participant.display_name);
            setModalError(null);
          }}
          onRecoverParticipant={(participant) => void handleParticipantRecovery(participant)}
          onDropParticipant={(participant) => void handleParticipantDrop(participant)}
          onCounterAdd={() => {
            setCounterName("");
            setModalError(null);
            setCounterOpen(true);
          }}
          onDemoWalkIn={
            demoMode && authenticated ? () => void handleDemoWalkIn() : undefined
          }
          onMatchSelect={
            authenticated && !present
              ? (match) => {
                  setPhoneOpen(false);
                  setInspectorMatchId(match.id);
                  setMenuOpen(false);
                }
              : undefined
          }
          selectedMatchId={authenticated && !present ? inspectorMatchId : null}
          onRunAgain={
            selectedEvent || tournamentView
              ? () => {
                  setRunAgainTarget(
                    selectedEvent ??
                      ({
                        id: tournamentView!.id,
                        name: tournamentView!.name,
                        series_tag: tournamentView!.series_tag,
                        format: tournamentView!.format,
                        state: tournamentView!.state,
                        registration_open: tournamentView!.registration_open,
                        round_count: tournamentView!.round_count,
                        top_cut_size: tournamentView!.top_cut_size,
                        current_round: tournamentView!.current_round,
                        participant_count: playerCount,
                        revision: tournamentView!.revision,
                        created_at: tournamentView!.created_at,
                        started_at: tournamentView!.started_at,
                        completed_at: tournamentView!.completed_at,
                        credential_purged_at: tournamentView!.credential_purged_at,
                        preset_id: null,
                        seed: 0,
                        tables_count: null,
                        archived_at: null,
                      } as TournamentSummary)
                  );
                }
              : undefined
          }
          onExport={() => void handleExport("csv")}
        />

        {authenticated && !present && disputedMatches.length > 0 ? (
          <button
            type="button"
            className="dispute-jump"
            onClick={() => {
              setView("bracket");
              setPhoneOpen(false);
              setInspectorMatchId(disputedMatches[0]!.id);
            }}
          >
            <span aria-hidden="true">!</span>{" "}
            {disputedMatches.length} DISPUTE{disputedMatches.length === 1 ? "" : "S"} — REVIEW
          </button>
        ) : null}
      </div>
    );
  }

  const renderRail = () => (
    <aside
      id="app-rail"
      className={"app-rail" + (railOpen ? " is-open" : "")}
      aria-label="Events and navigation"
    >
      <div className="app-rail__brand">
        <a href="/" className="app-brand" aria-label="HomeBracket home">
          HOME<span>BRACKET</span>
        </a>
      </div>

      <button
        type="button"
        className="app-new-event"
        onClick={() => {
          if (!authenticated) setUnlockOpen(true);
          else setNewEventOpen(true);
        }}
      >
        + NEW EVENT
      </button>

      <nav className="app-rail__events" aria-label="Tournament list">
        {liveEvents.length > 0 ? (
          <section className="rail-group" aria-labelledby="rail-live-title">
            <h2 id="rail-live-title" className="rail-group__title">
              <span className="rail-dot rail-dot--live" aria-hidden="true" />
              LIVE
            </h2>
            {liveEvents.map((event) => {
              const selected = selectedId === event.id;
              const disputed = selected && disputedMatches.length > 0;
              return (
                <button
                  key={event.id}
                  type="button"
                  className={"rail-event" + (selected ? " is-selected" : "")}
                  aria-current={selected ? "true" : undefined}
                  data-testid={"rail-event-" + event.id}
                  onClick={() => selectEvent(event.id)}
                >
                  <span className="rail-event__name">{event.name}</span>
                  <span className="rail-event__meta mono">
                    {event.participant_count}p · R{event.current_round}/{event.round_count || "—"}
                  </span>
                  {disputed ? (
                    <span className="rail-event__alert" aria-label={`${disputedMatches.length} disputes`}>
                      ! Dispute
                    </span>
                  ) : null}
                </button>
              );
            })}
          </section>
        ) : null}

        {registeringEvents.length > 0 ? (
          <section className="rail-group" aria-labelledby="rail-registering-title">
            <h2 id="rail-registering-title" className="rail-group__title">
              <span className="rail-dot rail-dot--gold" aria-hidden="true" />
              REGISTERING
            </h2>
            {registeringEvents.map((event) => {
              const selected = selectedId === event.id;
              return (
                <button
                  key={event.id}
                  type="button"
                  className={"rail-event" + (selected ? " is-selected" : "")}
                  aria-current={selected ? "true" : undefined}
                  data-testid={"rail-event-" + event.id}
                  onClick={() => selectEvent(event.id)}
                >
                  <span className="rail-event__name">{event.name}</span>
                  <span className="rail-event__meta mono">
                    {event.participant_count}p · Open
                  </span>
                </button>
              );
            })}
          </section>
        ) : null}

        {authenticated && pastEvents.length > 0 ? (
          <section className="rail-group" aria-labelledby="rail-past-title">
            <h2 id="rail-past-title" className="rail-group__title rail-group__title--past">
              <span className="rail-dot rail-dot--past" aria-hidden="true" />
              PAST
            </h2>
            {pastEvents.map((event) => {
              const selected = selectedId === event.id;
              return (
                <button
                  key={event.id}
                  type="button"
                  className={"rail-event rail-event--past" + (selected ? " is-selected" : "")}
                  aria-current={selected ? "true" : undefined}
                  data-testid={"rail-event-" + event.id}
                  onClick={() => selectEvent(event.id)}
                >
                  <span className="rail-event__name">{event.name}</span>
                  <span className="rail-event__meta mono">
                    {formatLabel(event.format)} · {event.participant_count}p
                  </span>
                </button>
              );
            })}
          </section>
        ) : null}

        {events.length === 0 ? (
          <p className="rail-empty" role="status">
            {authenticated
              ? "No events yet — hit + NEW EVENT to open tonight's registration."
              : "No open events right now. Unlock Organizer to see past events and manage the desk."}
          </p>
        ) : null}
      </nav>

      <nav className="rail-dock" aria-label="Workspace views">
        <button
          type="button"
          className={"rail-dock__btn" + (view === "presets" ? " is-active" : "")}
          aria-current={view === "presets" ? "page" : undefined}
          onClick={() => {
            setView("presets");
            setInspectorMatchId(null);
          }}
        >
          Presets
        </button>
        <button
          type="button"
          className={"rail-dock__btn" + (view === "regulars" ? " is-active" : "")}
          aria-current={view === "regulars" ? "page" : undefined}
          onClick={() => {
            setView("regulars");
            setInspectorMatchId(null);
          }}
        >
          Regulars
        </button>
        <div className="rail-auth">
          {authenticated ? (
            <>
              <span className="pill pill--live" data-testid="organizer-active">
                Organizer Active
              </span>
              <button type="button" className="btn" onClick={() => void handleLock()}>
                Lock
              </button>
            </>
          ) : (
            <>
              <span className="pill pill--muted">Organizer Locked</span>
              {demoMode ? (
                <button
                  type="button"
                  className="btn btn-primary"
                  data-testid="demo-rail-enter-organizer"
                  disabled={loginBusy}
                  onClick={() => void handleDemoUnlock()}
                >
                  Enter Demo Organizer
                </button>
              ) : null}
              <button
                type="button"
                className={"btn" + (demoMode ? "" : " btn-primary")}
                onClick={() => {
                  setLoginError(null);
                  setUnlockOpen(true);
                }}
              >
                Unlock Organizer
              </button>
            </>
          )}
        </div>
      </nav>
    </aside>
  );

  const renderTopbar = () => (
    <header className="app-topbar">
      <div className="app-topbar__left">
        <button
          type="button"
          className="btn app-rail-toggle"
          aria-controls="app-rail"
          aria-expanded={railOpen}
          aria-label="Toggle event sidebar"
          onClick={() => setRailOpen((open) => !open)}
        >
          <span aria-hidden="true">☰</span>
        </button>
        <h1 className="app-topbar__title" title={activeTitle}>
          {activeTitle}
        </h1>
        {activeFormat ? (
          <span className="pill pill--round app-topbar__format">
            {formatLabel(activeFormat)}
            {activeRoundCount > 0 ? ` · R${activeRound}/${activeRoundCount}` : ""}
          </span>
        ) : null}
        <span
          className={
            conn === "live"
              ? "pill pill--live app-live-pill"
              : conn === "reconnecting"
                ? "pill pill--reconnecting app-live-pill"
                : "pill pill--muted app-live-pill"
          }
          role="status"
          data-conn-state={conn}
        >
          <span aria-hidden="true">●</span>{" "}
          {conn === "live" ? "LIVE" : conn === "reconnecting" ? "RECONNECTING" : "OFFLINE"}
        </span>
      </div>

      <div
        className="workspace-tabs"
        role="tablist"
        aria-label="Workspace views"
        onKeyDown={handleTabKeys}
      >
        {TAB_VIEWS.map((tab) => {
          const label = tab.id === "players" ? `Players (${playerCount})` : tab.label;
          const selected = view === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              id={`workspace-tab-${tab.id}`}
              aria-selected={selected}
              aria-controls={`workspace-panel-${tab.id}`}
              tabIndex={selected ? 0 : -1}
              className={"workspace-tab" + (selected ? " is-active" : "")}
              onClick={() => setView(tab.id)}
            >
              {label}
            </button>
          );
        })}
      </div>

      <div className="app-topbar__right">
        <button
          type="button"
          className="btn app-topbar__btn"
          disabled={!selectedId}
          onClick={() => setQrOpen(true)}
        >
          Join QR
        </button>
        <button type="button" className="btn app-topbar__btn" onClick={openPresenter}>
          Present
        </button>
        {selectedId ? (
          <a
            className="btn app-topbar__btn"
            href={`/t/${encodeURIComponent(selectedId)}/display`}
            target="_blank"
            rel="noopener noreferrer"
          >
            TV Tab
          </a>
        ) : (
          <button type="button" className="btn app-topbar__btn" disabled>
            TV Tab
          </button>
        )}
        <div className="event-menu-wrap" ref={menuRef}>
          <button
            type="button"
            className="btn app-topbar__btn app-menu-btn"
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            aria-label="Event menu"
            onClick={() => setMenuOpen((open) => !open)}
          >
            <span aria-hidden="true">⋯</span>
          </button>
          {menuOpen ? (
            <div className="event-menu" role="menu" aria-label="Event actions">
              <div className="event-menu__group">
                <p className="event-menu__label">Event</p>
                <button
                  type="button"
                  role="menuitem"
                  className="event-menu__item"
                  disabled={busy || !authenticated}
                  onClick={() => {
                    setMenuOpen(false);
                    if (!selectedEvent && !tournamentView) return;
                    setRunAgainTarget(
                      selectedEvent ??
                        ({
                          id: tournamentView!.id,
                          name: tournamentView!.name,
                          series_tag: tournamentView!.series_tag,
                          format: tournamentView!.format,
                          state: tournamentView!.state,
                          registration_open: tournamentView!.registration_open,
                          round_count: tournamentView!.round_count,
                          top_cut_size: tournamentView!.top_cut_size,
                          current_round: tournamentView!.current_round,
                          participant_count: playerCount,
                          revision: tournamentView!.revision,
                          created_at: tournamentView!.created_at,
                          started_at: tournamentView!.started_at,
                          completed_at: tournamentView!.completed_at,
                          credential_purged_at: tournamentView!.credential_purged_at,
                          preset_id: null,
                          seed: 0,
                          tables_count: null,
                          archived_at: null,
                        } as TournamentSummary)
                    );
                  }}
                >
                  Run Again
                </button>
                {activeState !== "COMPLETED" ? (
                  <button
                    type="button"
                    role="menuitem"
                    className="event-menu__item"
                    disabled={busy || !authenticated}
                    onClick={() => {
                      setMenuOpen(false);
                      void handleExport("json");
                    }}
                  >
                    Export JSON
                  </button>
                ) : null}
                <button
                  type="button"
                  role="menuitem"
                  className="event-menu__item"
                  disabled={busy || !authenticated || !selectedId}
                  onClick={() => {
                    setMenuOpen(false);
                    void handleExport("csv");
                  }}
                >
                  Export CSV
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="event-menu__item"
                  disabled={!selectedId}
                  onClick={() => {
                    setMenuOpen(false);
                    void openAudit();
                  }}
                >
                  Audit Log
                </button>
                {activeState === "IN_PROGRESS" && authenticated ? (
                  <button
                    type="button"
                    role="menuitem"
                    className="event-menu__item event-menu__item--danger"
                    disabled={busy}
                    onClick={() => {
                      setMenuOpen(false);
                      setConcludeForce(false);
                      setConcludeOpen(true);
                    }}
                  >
                    Conclude Event…
                  </button>
                ) : null}
              </div>
              <div className="event-menu__group" role="group" aria-label="Theme">
                <p className="event-menu__label">Theme</p>
                {THEMES.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="menuitemradio"
                    aria-checked={theme === item.id}
                    className={"event-menu__item event-menu__theme" + (theme === item.id ? " is-active" : "")}
                    onClick={() => {
                      setTheme(item.id);
                      setMenuOpen(false);
                    }}
                  >
                    <span className="event-menu__swatch" data-theme={item.id} aria-hidden="true" />
                    {item.label}
                    {theme === item.id ? <span aria-hidden="true"> ✓</span> : null}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      </div>
    </header>
  );

  const renderDemoBanner = () => (
    <div className="demo-banner" role="region" aria-label="Demo controls" data-testid="demo-banner">
      <div className="demo-banner__left">
        <span className="demo-badge">DEMO MODE</span>
        <button
          type="button"
          className="btn demo-banner__btn"
          data-testid="demo-reset-btn"
          disabled={busy}
          onClick={() => void handleDemoReset()}
        >
          Reset Data
        </button>
      </div>
      <div className="demo-banner__right">
        {!authenticated ? (
          <button
            type="button"
            className="btn btn-primary demo-banner__btn"
            data-testid="demo-enter-organizer"
            disabled={loginBusy}
            onClick={() => void handleDemoUnlock()}
          >
            Enter Demo Organizer
          </button>
        ) : null}
        {authenticated && selectedId && activeState === "LOBBY" ? (
          <button
            type="button"
            className="btn demo-banner__btn"
            data-testid="demo-walk-in"
            disabled={busy}
            onClick={() => void handleDemoWalkIn()}
          >
            + Simulate Walk-In
          </button>
        ) : null}
        {authenticated && selectedId && activeState === "IN_PROGRESS" ? (
          <button
            type="button"
            className="btn demo-banner__btn"
            data-testid="demo-sim-reports"
            disabled={busy}
            onClick={() => void handleDemoSimulateReports()}
          >
            Simulate Player Reports
          </button>
        ) : null}
        {selectedId && activeState !== "COMPLETED" ? (
          <button
            type="button"
            className={"btn demo-banner__btn" + (phoneOpen ? " is-active" : "")}
            data-testid="demo-phone-toggle"
            aria-pressed={phoneOpen}
            onClick={() => {
              setPhoneOpen((open) => {
                const next = !open;
                if (next) setInspectorMatchId(null);
                return next;
              });
            }}
          >
            Live Phone Preview
          </button>
        ) : null}
      </div>
    </div>
  );

  const joinUrl = (() => {
    if (!selectedId) return "";
    const origin =
      typeof window !== "undefined" && window.location.origin ? window.location.origin : "";
    return `${origin}/t/${encodeURIComponent(selectedId)}/join`;
  })();

  return (
    <div
      className={
        "app-workspace backplate" +
        (present ? " is-present" : "") +
        (showDemoBanner ? " app-shell--demo" : "") +
        (phoneDrawerOpen ? " app-shell--phone" : "")
      }
      data-backplate={theme}
      data-testid="app-workspace"
      data-present={present ? "true" : "false"}
      data-demo-mode={demoMode ? "true" : "false"}
    >
      {showDemoBanner ? renderDemoBanner() : null}
      {!present ? renderRail() : null}
      <div className="app-main">
        {!present ? renderTopbar() : null}
        <div className="app-body">
          <main
            id={view === "bracket" || view === "standings" || view === "players" ? `workspace-panel-${view}` : "workspace-panel"}
            className="app-stage"
            data-view={view}
            role={
              view === "bracket" || view === "standings" || view === "players"
                ? "tabpanel"
                : undefined
            }
            aria-labelledby={
              view === "bracket" || view === "standings" || view === "players"
                ? `workspace-tab-${view}`
                : undefined
            }
          >
            {dataError ? (
              <p className="app-data-error" role="alert">
                {dataError}
              </p>
            ) : null}
            {renderStageView()}
          </main>

          {authenticated && !present && inspectorMatch && snapshot ? (
            <MatchInspector
              match={inspectorMatch}
              snapshot={snapshot}
              preview={preview}
              busy={busy}
              onRefresh={refreshAll}
              onNotify={notify}
              onClose={() => setInspectorMatchId(null)}
            />
          ) : null}
        </div>
      </div>

      {phoneDrawerOpen && selectedId ? (
        <DemoPhoneDrawer
          key={`${selectedId}:${phoneResetCounter}`}
          tournamentId={selectedId}
          participants={snapshot?.participants ?? []}
          preview={preview}
          onClose={() => setPhoneOpen(false)}
          onNotify={notify}
        />
      ) : null}

      {present ? (
        <button type="button" className="present-exit" onClick={() => setPresent(false)}>
          Exit Present (Esc)
        </button>
      ) : null}

      {/* -------- New Event modal -------- */}
      {newEventOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setNewEventOpen(false)} aria-hidden="true" />
          <div className="app-modal app-modal--wide" role="dialog" aria-modal="true" aria-labelledby="new-event-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Open registration</p>
                <h2 id="new-event-title" className="app-modal__title">
                  New Event
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setNewEventOpen(false)}>
                Close
              </button>
            </header>
            {neError ? (
              <p className="field-error" role="alert">
                {neError}
              </p>
            ) : null}
            <form className="app-form" onSubmit={handleCreateEvent}>
              <div className="field">
                <label htmlFor="new-event-name">Event name</label>
                <input
                  id="new-event-name"
                  type="text"
                  maxLength={48}
                  value={neName}
                  autoFocus
                  placeholder="e.g. Friday Night Swiss"
                  onChange={(event) => setNeName(event.target.value)}
                />
              </div>
              <div className="field">
                <label htmlFor="new-event-series">Series tag (optional)</label>
                <input
                  id="new-event-series"
                  type="text"
                  maxLength={24}
                  value={neSeries}
                  placeholder="e.g. Friday"
                  onChange={(event) => setNeSeries(event.target.value)}
                />
              </div>
              <div className="field">
                <span className="field-label">Format</span>
                <div className="segmented" role="group" aria-label="Event format">
                  {(["SWISS_TOP_CUT", "SINGLE_ELIMINATION"] as TournamentFormat[]).map((value) => (
                    <button
                      key={value}
                      type="button"
                      className={"segmented__btn" + (neFormat === value ? " is-active" : "")}
                      aria-pressed={neFormat === value}
                      onClick={() => setNeFormat(value)}
                    >
                      {formatLabel(value)}
                    </button>
                  ))}
                </div>
              </div>
              {neFormat === "SWISS_TOP_CUT" ? (
                <div className="app-form__row">
                  <div className="field">
                    <label htmlFor="new-event-rounds">Swiss rounds</label>
                    <input
                      id="new-event-rounds"
                      type="number"
                      min={1}
                      max={16}
                      value={neRounds}
                      onChange={(event) => setNeRounds(event.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label htmlFor="new-event-cut">Top cut</label>
                    <select
                      id="new-event-cut"
                      value={neTopCut}
                      onChange={(event) => setNeTopCut(event.target.value)}
                    >
                      <option value="0">No top cut</option>
                      <option value="2">Top 2</option>
                      <option value="4">Top 4</option>
                      <option value="8">Top 8</option>
                    </select>
                  </div>
                </div>
              ) : null}
              <p className="field-hint">Opens in the lobby. No accounts or emails.</p>
              <div className="export-bar">
                <button type="submit" className="btn btn-primary" disabled={busy || !neName.trim()}>
                  Create Event
                </button>
                <button type="button" className="btn" onClick={() => setNewEventOpen(false)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {/* -------- Unlock modal -------- */}
      {unlockOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setUnlockOpen(false)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="unlock-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Shop desk</p>
                <h2 id="unlock-title" className="app-modal__title">
                  Unlock Organizer
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setUnlockOpen(false)}>
                Close
              </button>
            </header>
            <p className="regulars-note">Organizer access only.</p>
            {demoMode ? (
              <div className="demo-unlock-row">
                <p className="regulars-note">Demo mode — no passcode needed.</p>
                <button
                  type="button"
                  className="btn btn-primary"
                  data-testid="demo-modal-enter-organizer"
                  disabled={loginBusy}
                  onClick={() => void handleDemoUnlock()}
                >
                  Enter Demo Organizer
                </button>
              </div>
            ) : null}
            {loginError ? (
              <p className="field-error" role="alert">
                {loginError}
              </p>
            ) : null}
            <form className="app-form" onSubmit={handleUnlock}>
              <div className="field">
                <label htmlFor="organizer-passcode">Passcode</label>
                <input
                  id="organizer-passcode"
                  type="password"
                  value={passcode}
                  autoFocus
                  autoComplete="off"
                  onChange={(event) => setPasscode(event.target.value)}
                />
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={loginBusy || checkingSession}
                >
                  {loginBusy ? "Unlocking…" : "Unlock"}
                </button>
                <button type="button" className="btn" onClick={() => setUnlockOpen(false)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {/* -------- Join QR modal -------- */}
      {qrOpen && selectedId ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setQrOpen(false)} aria-hidden="true" />
          <div className="app-modal qr-modal" role="dialog" aria-modal="true" aria-labelledby="join-qr-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Scan to check in</p>
                <h2 id="join-qr-title" className="app-modal__title">
                  Join {activeTitle}
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setQrOpen(false)}>
                Close
              </button>
            </header>
            <div className="qr-modal__plate">
              {preview ? (
                <LocalQr seed={selectedId} label={`Join QR for ${activeTitle}`} />
              ) : (
                <img
                  src={api.admin.eventJoinQrUrl(selectedId)}
                  alt={`Join QR for ${activeTitle}`}
                  width={320}
                  height={320}
                />
              )}
            </div>
            <code className="qr-url">{joinUrl}</code>
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
                    void navigator.clipboard.writeText(joinUrl).catch(() => undefined);
                  }
                  notify(`Copied ${joinUrl}`);
                }}
              >
                Copy Join Link
              </button>
              <button type="button" className="btn" onClick={() => setQrOpen(false)}>
                Done
              </button>
            </div>
            <p className="regulars-note">Generated locally — no third-party QR service.</p>
          </div>
        </div>
      ) : null}

      {/* -------- Rename modal (lobby stage action) -------- */}
      {renameTarget ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setRenameTarget(null)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="stage-rename-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Rename player</p>
                <h2 id="stage-rename-title" className="app-modal__title">
                  {renameTarget.display_name}
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setRenameTarget(null)}>
                Close
              </button>
            </header>
            {modalError ? (
              <p className="field-error" role="alert">
                {modalError}
              </p>
            ) : null}
            <form className="app-form" onSubmit={handleRenameSubmit}>
              <div className="field">
                <label htmlFor="stage-rename-input">Display name</label>
                <input
                  id="stage-rename-input"
                  type="text"
                  maxLength={24}
                  value={renameDraft}
                  autoFocus
                  onChange={(event) => setRenameDraft(event.target.value)}
                />
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={modalBusy || renameDraft.trim().length === 0}
                >
                  Save Name
                </button>
                <button type="button" className="btn" onClick={() => setRenameTarget(null)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {/* -------- Counter check-in modal -------- */}
      {counterOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setCounterOpen(false)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="stage-counter-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">5-min single-use pass</p>
                <h2 id="stage-counter-title" className="app-modal__title">
                  Counter Check-In
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setCounterOpen(false)}>
                Close
              </button>
            </header>
            {modalError ? (
              <p className="field-error" role="alert">
                {modalError}
              </p>
            ) : null}
            <p className="regulars-note">5-min single-use pass — signs out the old phone.</p>
            <form className="app-form" onSubmit={handleCounterSubmit}>
              <div className="field">
                <label htmlFor="stage-counter-name">Player alias</label>
                <input
                  id="stage-counter-name"
                  type="text"
                  maxLength={24}
                  value={counterName}
                  autoFocus
                  placeholder="Self-chosen display name"
                  onChange={(event) => setCounterName(event.target.value)}
                />
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={modalBusy || counterName.trim().length === 0}
                >
                  Mint Pass QR
                </button>
                <button type="button" className="btn" onClick={() => setCounterOpen(false)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {/* -------- Run Again confirm -------- */}
      {runAgainTarget ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setRunAgainTarget(null)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="run-again-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Fresh night</p>
                <h2 id="run-again-title" className="app-modal__title">
                  Run Again?
                </h2>
              </div>
            </header>
            <p className="regulars-note">&quot;{runAgainTarget.name}&quot; — same format, fresh roster.</p>
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy}
                onClick={() => void handleRunAgain(runAgainTarget)}
              >
                Run Again
              </button>
              <button type="button" className="btn" onClick={() => setRunAgainTarget(null)}>
                Cancel
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* -------- Conclude confirm -------- */}
      {concludeOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setConcludeOpen(false)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="conclude-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">End the event</p>
                <h2 id="conclude-title" className="app-modal__title">
                  Conclude Event?
                </h2>
              </div>
            </header>
            <p className="regulars-note">
              This immediately purges every participant session cookie and recovery token. Players
              will need a fresh pass (recovery QR or counter check-in). Unresolved matches are
              voided and this cannot be undone.
            </p>
            {unresolvedCount > 0 ? (
              <label className="series-chip check-label">
                <input
                  type="checkbox"
                  checked={concludeForce}
                  onChange={(event) => setConcludeForce(event.target.checked)}
                />
                Force conclude — void {unresolvedCount} unresolved match
                {unresolvedCount === 1 ? "" : "es"}
              </label>
            ) : null}
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy || (unresolvedCount > 0 && !concludeForce)}
                onClick={() => void handleConclude()}
              >
                Confirm Conclude
              </button>
              <button type="button" className="btn" onClick={() => setConcludeOpen(false)}>
                Cancel
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {/* -------- Audit log modal -------- */}
      {auditOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setAuditOpen(false)} aria-hidden="true" />
          <div className="app-modal app-modal--wide app-audit-modal" role="dialog" aria-modal="true" aria-labelledby="audit-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Immutable organizer trail</p>
                <h2 id="audit-title" className="app-modal__title">
                  Audit Log — {activeTitle}
                </h2>
              </div>
              <button type="button" className="btn" onClick={() => setAuditOpen(false)}>
                Close
              </button>
            </header>
            {auditError ? (
              <p className="field-error" role="alert">
                {auditError}
              </p>
            ) : null}
            {auditEvents.length === 0 ? (
              <div className="workspace-empty" role="status">
                <p>No audit events yet for this event.</p>
              </div>
            ) : (
              <div className="table-plate">
                <table className="data-table admin-table audit-table">
                  <caption>
                    Append-only audit events — timestamp, action, actor, target and sanitized
                    details. No PII or secrets.
                  </caption>
                  <thead>
                    <tr>
                      <th scope="col">Timestamp</th>
                      <th scope="col">Action</th>
                      <th scope="col">Actor</th>
                      <th scope="col">Target</th>
                      <th scope="col">Details</th>
                    </tr>
                  </thead>
                  <tbody>
                    {auditEvents.map((event) => (
                      <tr key={event.id}>
                        <td className="mono">
                          <time dateTime={new Date(event.occurred_at).toISOString()}>
                            {formatTimestamp(event.occurred_at)}
                          </time>
                        </td>
                        <td>{event.action}</td>
                        <td>{event.actor_type === "ORGANIZER" ? "Organizer" : "System"}</td>
                        <td>
                          {event.target_kind
                            ? event.target_kind + (event.target_id ? " · " + event.target_id : "")
                            : event.target_id ?? "—"}
                        </td>
                        <td className="wrap-cell">
                          {event.reason ? "Reason: " + event.reason + " · " : ""}
                          {safeAuditDetail(event.detail)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      ) : null}

      {/* -------- Recovery QR modal -------- */}
      {recovery ? (
        <RecoveryQrModal
          recovery={recovery.recovery}
          participantName={recovery.participantName}
          onNotify={notify}
          onClose={() => setRecovery(null)}
          onMintReplacement={
            !preview && recovery.participantId ? handleMintReplacement : undefined
          }
        />
      ) : null}

      {toast ? (
        <div className="app-toast" role="status" aria-live="polite">
          {toast}
        </div>
      ) : null}
    </div>
  );
}

export default AppWorkspace;
