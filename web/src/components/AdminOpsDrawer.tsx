import { useEffect, useMemo, useRef, useState } from "react";
import type {
  MatchView,
  ParticipantView,
  RecoveryView,
  TournamentSnapshot,
  TournamentSummary,
} from "../contracts";
import { api, ApiError } from "../api";
import { RecoveryQrModal } from "./QrSheetModal";

const DONE_STATUSES = new Set(["CONFIRMED", "BYE", "VOIDED"]);

function messageFor(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error && error.message) return error.message;
  return "The action could not be completed. Try again.";
}

function matchStatusLabel(status: MatchView["status"]): string {
  return status === "PENDING_CONFIRM" ? "PENDING CONFIRM" : status;
}

export interface OpsRecoveryState {
  recovery: RecoveryView;
  participantName: string;
  participantId?: string;
}

export interface AdminOpsDrawerProps {
  open: boolean;
  onClose: () => void;
  tournament: TournamentSummary | null;
  snapshot: TournamentSnapshot | null;
  revision?: number;
  preview?: boolean;
  initialOverrideMatchId?: string | null;
  initialRecovery?: OpsRecoveryState | null;
  onChanged?: () => void | Promise<void>;
  onNotify?: (message: string) => void;
}

/**
 * 1-tap Live Player & Round Ops slide-over for the selected tournament.
 * Every mutation goes through the cookie-only API client; preview instances
 * never touch the network.
 */
export function AdminOpsDrawer({
  open,
  onClose,
  tournament,
  snapshot,
  revision,
  preview = false,
  initialOverrideMatchId = null,
  initialRecovery = null,
  onChanged,
  onNotify,
}: AdminOpsDrawerProps) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [overrideTarget, setOverrideTarget] = useState<string | null>(
    initialOverrideMatchId,
  );
  const [overrideWinner, setOverrideWinner] = useState("");
  const [overrideReason, setOverrideReason] = useState("");
  const [swapA, setSwapA] = useState("");
  const [swapB, setSwapB] = useState("");
  const [byePlayerId, setByePlayerId] = useState("");
  const [lateJoinName, setLateJoinName] = useState("");
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [recovery, setRecovery] = useState<OpsRecoveryState | null>(
    initialRecovery,
  );
  const [concludeOpen, setConcludeOpen] = useState(false);
  const [concludeForce, setConcludeForce] = useState(false);

  const recoveryRef = useRef<OpsRecoveryState | null>(recovery);
  recoveryRef.current = recovery;
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const autoOverrideRef = useRef<string | null>(initialOverrideMatchId);

  const participants = snapshot?.participants ?? [];
  const participantMap = useMemo(
    () => new Map(participants.map((p) => [p.id, p])),
    [participants],
  );
  const activeRound =
    snapshot?.rounds.find((round) => round.status === "ACTIVE") ?? null;
  const state =
    snapshot?.tournament.state ?? tournament?.state ?? ("LOBBY" as const);
  const tid = snapshot?.tournament.id ?? tournament?.id ?? null;
  const title = snapshot?.tournament.name ?? tournament?.name ?? "Tournament";
  const isCompleted = state === "COMPLETED";
  const isLive = state === "IN_PROGRESS";

  const activeParticipants = participants.filter((p) => p.status === "ACTIVE");
  const byeParticipantId =
    activeRound?.matches.find((m) => m.status === "BYE")?.seats[0]
      ?.participant_id ?? null;
  const reviewMatches = activeRound
    ? [...activeRound.matches]
        .filter(
          (m) =>
            m.status === "DISPUTED" ||
            m.status === "OPEN" ||
            m.status === "PENDING_CONFIRM",
        )
        .sort(
          (a, b) =>
            (a.status === "DISPUTED" ? 0 : 1) -
              (b.status === "DISPUTED" ? 0 : 1) || a.match_index - b.match_index,
        )
    : [];
  const openMatches = activeRound
    ? activeRound.matches.filter(
        (m) => m.status === "OPEN" && m.seats.length === 2,
      )
    : [];
  const openSeats = openMatches.flatMap((m) =>
    m.seats.map((seat) => ({ match: m, seat })),
  );
  const unresolvedCount = (snapshot?.rounds ?? [])
    .flatMap((round) => round.matches)
    .filter((m) => !DONE_STATUSES.has(m.status)).length;
  const roundFinished =
    !!activeRound &&
    activeRound.matches.length > 0 &&
    activeRound.matches.every((m) => DONE_STATUSES.has(m.status));
  const lateJoinAllowed =
    !isCompleted &&
    (state === "LOBBY" ||
      (state === "IN_PROGRESS" && activeRound?.stage === "SWISS"));
  const advanceLabel =
    activeRound?.stage === "SWISS" &&
    snapshot &&
    snapshot.tournament.current_round >= snapshot.tournament.round_count &&
    (snapshot.tournament.top_cut_size ?? 0) > 0
      ? "Start Top Cut"
      : "Advance Round";

  // Auto-open the override form on the first disputed match.
  useEffect(() => {
    if (!activeRound) return;
    const disputed = activeRound.matches.find((m) => m.status === "DISPUTED");
    if (disputed && autoOverrideRef.current !== disputed.id) {
      autoOverrideRef.current = disputed.id;
      setOverrideTarget(disputed.id);
      setOverrideWinner("");
      setOverrideReason("");
    }
  }, [activeRound]);

  // Focus trap: focus enters the drawer, Esc closes, and focus returns to the invoker.
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const node = drawerRef.current;
    node?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      // A recovery modal stacked above owns its own Esc/Tab handling.
      if (recoveryRef.current) return;
      if (event.key === "Escape") {
        event.preventDefault();
        closeRef.current();
        return;
      }
      if (event.key !== "Tab" || !node) return;
      const focusables = node.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      );
      if (focusables.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusables[0]!;
      const last = focusables[focusables.length - 1]!;
      if (event.shiftKey) {
        if (document.activeElement === first || document.activeElement === node) {
          event.preventDefault();
          last.focus();
        }
      } else if (document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      previous?.focus?.();
    };
  }, [open]);

  async function runAction(
    action: () => Promise<void>,
    successMessage?: string,
  ): Promise<void> {
    if (preview) {
      onNotify?.("Preview mode — no changes were sent to the server.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await action();
      if (successMessage) onNotify?.(successMessage);
      await onChanged?.();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  function handleStart(): void {
    if (!tid) return;
    void runAction(async () => {
      await api.admin.startTournament(tid, {});
    }, "Tournament started — round 1 is live.");
  }

  async function handleAdvance(): Promise<void> {
    if (preview) {
      onNotify?.("Preview mode — no changes were sent to the server.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onChanged?.();
      onNotify?.(
        "Round state refreshed — the server advances rounds automatically once every match is final.",
      );
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  function handleConfirmConclude(): void {
    if (!tid) return;
    const force = unresolvedCount > 0;
    void runAction(async () => {
      await api.admin.concludeTournament(tid, force ? { force: true } : {});
      setConcludeOpen(false);
      setConcludeForce(false);
    }, "Tournament concluded — participant sessions and recovery tokens are purged.");
  }

  function chooseOverride(matchId: string): void {
    if (overrideTarget === matchId) {
      const match = reviewMatches.find((m) => m.id === matchId);
      if (match && match.status !== "DISPUTED") {
        setOverrideTarget(null);
        setOverrideWinner("");
        setOverrideReason("");
      }
      return;
    }
    setOverrideTarget(matchId);
    setOverrideWinner("");
    setOverrideReason("");
  }

  function handleOverride(matchId: string): void {
    if (!tid) return;
    const reason = overrideReason.trim();
    if (!overrideWinner || reason.length === 0) {
      setError("Pick a winner and enter a reason before applying the override.");
      return;
    }
    const expected = revision ?? snapshot?.tournament.revision;
    void runAction(async () => {
      await api.admin.resolveMatch(tid, matchId, {
        winner_id: overrideWinner,
        reason,
        ...(expected !== undefined ? { expected_revision: expected } : {}),
      });
      setOverrideTarget(null);
      setOverrideWinner("");
      setOverrideReason("");
    }, "Match result overridden — reason recorded in the audit log.");
  }

  function handleSwapMatch(matchId: string): void {
    if (!tid) return;
    void runAction(async () => {
      await api.admin.swapMatchSeats(tid, matchId);
    }, "Seats swapped on the open match.");
  }

  function handleRoundSwap(): void {
    if (!tid || !activeRound || !swapA || !swapB || swapA === swapB) return;
    const parseSeat = (raw: string): { match_id: string; slot: 0 | 1 } => {
      const [matchId, slotRaw] = raw.split("|");
      return {
        match_id: matchId ?? "",
        slot: (slotRaw === "1" ? 1 : 0) as 0 | 1,
      };
    };
    const seatA = parseSeat(swapA);
    const seatB = parseSeat(swapB);
    void runAction(async () => {
      await api.admin.swapRoundSeats(tid, activeRound.id, {
        seat_a: seatA,
        seat_b: seatB,
      });
      setSwapA("");
      setSwapB("");
    }, "Seats swapped between open matches.");
  }

  function handleBye(): void {
    if (!tid || !activeRound || !byePlayerId) return;
    void runAction(async () => {
      await api.admin.swapBye(tid, activeRound.id, byePlayerId);
      setByePlayerId("");
    }, "BYE updated for the next pairing.");
  }

  async function handleLateJoin(): Promise<void> {
    if (!tid) return;
    const displayName = lateJoinName.trim();
    if (!displayName) {
      setError("Enter the late player's display name.");
      return;
    }
    if (!lateJoinAllowed) {
      setError(
        isCompleted
          ? "This tournament is completed — late join is closed."
          : "Late join is only allowed in the lobby or during Swiss rounds.",
      );
      return;
    }
    if (preview) {
      onNotify?.("Preview mode — no late join was sent to the server.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const added = await api.admin.addParticipant(tid, displayName);
      const issued = await api.admin.issueRecovery(tid, added.participant.id);
      setLateJoinName("");
      setRecovery({
        recovery: issued.recovery,
        participantName: added.participant.display_name,
        participantId: added.participant.id,
      });
      onNotify?.(
        added.participant.display_name +
          " added — pairs from the next round with 0 points. Recovery QR is valid for 5 minutes.",
      );
      await onChanged?.();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  function handleSaveRename(participantId: string): void {
    if (!tid) return;
    const draft = renameDraft.trim();
    if (!draft) {
      setError("Enter a display name before saving.");
      return;
    }
    void runAction(async () => {
      await api.admin.renameParticipant(tid, participantId, draft);
      setRenamingId(null);
    }, "Display name updated — the rename is audited.");
  }

  function handleDrop(participant: ParticipantView): void {
    if (!tid) return;
    void runAction(async () => {
      await api.admin.dropParticipant(tid, participant.id);
    }, participant.display_name + " dropped — sessions revoked and unconfirmed matches forfeited.");
  }

  function handleReenter(participant: ParticipantView): void {
    if (!tid) return;
    void runAction(async () => {
      await api.admin.reenterParticipant(tid, participant.id);
    }, participant.display_name + " re-entered — pairs from the next round.");
  }

  async function handleRecovery(participant: ParticipantView): Promise<void> {
    if (!tid) return;
    if (preview) {
      onNotify?.("Preview mode — no recovery QR was minted.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const issued = await api.admin.issueRecovery(tid, participant.id);
      setRecovery({
        recovery: issued.recovery,
        participantName: participant.display_name,
        participantId: participant.id,
      });
      onNotify?.(
        "Recovery QR minted for " +
          participant.display_name +
          " — 5 minutes, one use.",
      );
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleMintReplacement(): Promise<void> {
    if (!tid || !recovery?.participantId) return;
    if (preview) {
      onNotify?.("Preview mode — no replacement QR was minted.");
      return;
    }
    setError(null);
    try {
      const issued = await api.admin.issueRecovery(tid, recovery.participantId);
      setRecovery({
        recovery: issued.recovery,
        participantName: recovery.participantName,
        participantId: recovery.participantId,
      });
      onNotify?.("Replacement recovery QR minted — any earlier code is revoked.");
    } catch (err) {
      setError(messageFor(err));
    }
  }

  if (!open) return null;

  return (
    <>
      <div
        className="modal-backdrop no-print"
        onClick={onClose}
        aria-hidden="true"
      />
      <div
        className="admin-ops-drawer ops-drawer"
        role="dialog"
        aria-modal="true"
        aria-labelledby="ops-drawer-title"
        data-testid="admin-ops-drawer"
        ref={drawerRef}
        tabIndex={-1}
      >
        <div className="drawer__header">
          <div>
            <p className="eyebrow">Live Player &amp; Round Ops</p>
            <h2 id="ops-drawer-title" className="surface-title">
              {title}
            </h2>
          </div>
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
        <div className="chip-row">
          <span
            className={
              state === "IN_PROGRESS"
                ? "pill pill--live"
                : state === "LOBBY"
                  ? "pill pill--gold"
                  : "pill pill--muted"
            }
          >
            {state === "IN_PROGRESS" ? "LIVE" : state}
          </span>
          <span className="pill pill--round">
            Round {snapshot?.tournament.current_round ?? 0} /{" "}
            {snapshot?.tournament.round_count ?? tournament?.round_count ?? 0}
          </span>
          {activeRound && (
            <span className="pill">
              {activeRound.stage === "SWISS"
                ? "Swiss"
                : activeRound.stage === "TOP_CUT"
                  ? "Top Cut"
                  : "Single Elim"}
            </span>
          )}
          {tournament?.tables_count != null && (
            <span className="pill">Tables {tournament.tables_count}</span>
          )}
        </div>

        {error && (
          <p className="field-error" role="alert">
            {error}
          </p>
        )}

        <section className="plate admin-panel" aria-label="Tournament lifecycle">
          <h3 className="eyebrow">Lifecycle</h3>
          <div className="export-bar">
            {state === "LOBBY" && (
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy || activeParticipants.length < 2}
                onClick={handleStart}
              >
                Start Tournament
              </button>
            )}
            {isLive && (
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy || !roundFinished}
                onClick={() => void handleAdvance()}
              >
                {advanceLabel}
              </button>
            )}
            {isLive && (
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => setConcludeOpen(true)}
              >
                Conclude Tournament
              </button>
            )}
          </div>
          {state === "LOBBY" && activeParticipants.length < 2 && (
            <p className="field-hint">
              At least 2 active players are needed before the tournament can start.
            </p>
          )}
          <p className="regulars-note">
            Rounds advance automatically when every match on the active round is
            final. Round undo is not available in Wave 1 — completed rounds are
            immutable.
          </p>
          {isCompleted && (
            <p className="regulars-note">
              Completed — participant sessions and recovery tokens were purged at
              conclusion. Roster operations are locked.
            </p>
          )}
          {concludeOpen && isLive && (
            <div
              className="disclosure-card"
              role="group"
              aria-label="Confirm conclude tournament"
            >
              <p>
                <strong>Conclude &quot;{title}&quot;?</strong> This immediately
                purges every participant session cookie and recovery token.
                Players will need a fresh pass (recovery QR or counter check-in).
                Unresolved matches are voided and this cannot be undone.
              </p>
              {unresolvedCount > 0 && (
                <label className="series-chip check-label">
                  <input
                    type="checkbox"
                    checked={concludeForce}
                    onChange={(event) => setConcludeForce(event.target.checked)}
                  />
                  Force conclude — void {unresolvedCount} unresolved match
                  {unresolvedCount === 1 ? "" : "es"}
                </label>
              )}
              <div className="export-bar">
                <button
                  type="button"
                  className="btn btn-danger"
                  disabled={busy || (unresolvedCount > 0 && !concludeForce)}
                  onClick={handleConfirmConclude}
                >
                  Confirm Conclude
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={busy}
                  onClick={() => {
                    setConcludeOpen(false);
                    setConcludeForce(false);
                  }}
                >
                  Cancel
                </button>
              </div>
            </div>
          )}
        </section>

        <section className="plate admin-panel" aria-label="Disputed and open matches">
          <div className="section-head">
            <div>
              <h3 className="eyebrow">Disputed &amp; Open Matches</h3>
              <p className="regulars-note">
                Overrides require a winner and a reason; every override is
                written to the immutable audit log.
              </p>
            </div>
            <span className="pill">{reviewMatches.length} to review</span>
          </div>
          {!activeRound ? (
            <p className="empty-state">
              No active round yet — start the tournament to pair matches.
            </p>
          ) : reviewMatches.length === 0 ? (
            <p className="empty-state">
              No disputed or open matches on this round.
            </p>
          ) : (
            <div className="admin-panel">
              {reviewMatches.map((match) => {
                const disputed = match.status === "DISPUTED";
                const seatNames = match.seats.map(
                  (seat) =>
                    participantMap.get(seat.participant_id)?.display_name ??
                    seat.participant_id,
                );
                const isTarget = overrideTarget === match.id;
                return (
                  <div
                    className="preset-card"
                    key={match.id}
                    data-testid={"match-op-" + match.id}
                    role="group"
                    aria-label={
                      "Match " +
                      (match.match_index + 1) +
                      " table " +
                      (match.table_number ?? "unassigned")
                    }
                  >
                    <div className="section-head">
                      <div className="chip-row">
                        <span className="pill">
                          {match.table_number != null
                            ? "Table " + match.table_number
                            : "No table"}
                        </span>
                        <span
                          className={
                            disputed
                              ? "pill pill--disputed"
                              : match.status === "PENDING_CONFIRM"
                                ? "pill pill--gold"
                                : "pill pill--live"
                          }
                          role="status"
                        >
                          {matchStatusLabel(match.status)}
                        </span>
                      </div>
                      <button
                        type="button"
                        className={"btn" + (disputed ? " btn-danger" : "")}
                        disabled={busy || isCompleted}
                        onClick={() => chooseOverride(match.id)}
                      >
                        Override Result
                      </button>
                    </div>
                    <p className="display-name">
                      {seatNames.join(" vs ") || "Seats pending"}
                    </p>
                    {disputed && (
                      <p className="dispute-banner" role="alert">
                        Result mismatch — pick the winner.
                      </p>
                    )}
                    {match.status === "PENDING_CONFIRM" && (
                      <p className="regulars-note">
                        One report in — override to settle.
                      </p>
                    )}
                    {match.status === "OPEN" && (
                      <div className="export-bar">
                        <button
                          type="button"
                          className="btn"
                          disabled={busy || isCompleted}
                          onClick={() => handleSwapMatch(match.id)}
                        >
                          Swap Seats in Match
                        </button>
                      </div>
                    )}
                    {isTarget && (
                      <div className="name-form">
                        <div className="field">
                          <label htmlFor={"override-winner-" + match.id}>
                            Winner
                          </label>
                          <select
                            id={"override-winner-" + match.id}
                            value={overrideWinner}
                            onChange={(event) =>
                              setOverrideWinner(event.target.value)
                            }
                          >
                            <option value="">Pick the winner…</option>
                            {match.seats.map((seat) => (
                              <option
                                key={seat.participant_id}
                                value={seat.participant_id}
                              >
                                {participantMap.get(seat.participant_id)
                                  ?.display_name ?? seat.participant_id}
                              </option>
                            ))}
                          </select>
                        </div>
                        <div className="field">
                          <label htmlFor={"override-reason-" + match.id}>
                            Reason (required)
                          </label>
                          <input
                            id={"override-reason-" + match.id}
                            type="text"
                            maxLength={200}
                            value={overrideReason}
                            placeholder="e.g. Both players agreed Maya won"
                            onChange={(event) =>
                              setOverrideReason(event.target.value)
                            }
                          />
                        </div>
                        <div className="export-bar">
                          <button
                            type="button"
                            className="btn btn-primary"
                            disabled={
                              busy ||
                              isCompleted ||
                              !overrideWinner ||
                              overrideReason.trim().length === 0
                            }
                            onClick={() => handleOverride(match.id)}
                          >
                            Apply Override
                          </button>
                          <button
                            type="button"
                            className="btn"
                            disabled={busy}
                            onClick={() => {
                              setOverrideTarget(null);
                              setOverrideWinner("");
                              setOverrideReason("");
                            }}
                          >
                            Cancel
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <section className="plate admin-panel" aria-label="Seat and BYE operations">
          <h3 className="eyebrow">1-tap Seat &amp; BYE Ops</h3>
          {!activeRound ? (
            <p className="regulars-note">
              Seat swaps and BYE changes need an active round with OPEN matches.
            </p>
          ) : (
            <>
              <div className="field">
                <label htmlFor="swap-seat-a">Seat A — open matches only</label>
                <select
                  id="swap-seat-a"
                  value={swapA}
                  onChange={(event) => setSwapA(event.target.value)}
                >
                  <option value="">Pick a seated player…</option>
                  {openSeats.map(({ match, seat }) => {
                    const value = match.id + "|" + seat.slot;
                    const label =
                      (participantMap.get(seat.participant_id)?.display_name ??
                        seat.participant_id) +
                      " — Table " +
                      (match.table_number ?? "?");
                    return (
                      <option key={value} value={value}>
                        {label}
                      </option>
                    );
                  })}
                </select>
              </div>
              <div className="field">
                <label htmlFor="swap-seat-b">Seat B — open matches only</label>
                <select
                  id="swap-seat-b"
                  value={swapB}
                  onChange={(event) => setSwapB(event.target.value)}
                >
                  <option value="">Pick the other seated player…</option>
                  {openSeats.map(({ match, seat }) => {
                    const value = match.id + "|" + seat.slot;
                    const label =
                      (participantMap.get(seat.participant_id)?.display_name ??
                        seat.participant_id) +
                      " — Table " +
                      (match.table_number ?? "?");
                    return (
                      <option key={value} value={value}>
                        {label}
                      </option>
                    );
                  })}
                </select>
              </div>
              <div className="export-bar">
                <button
                  type="button"
                  className="btn"
                  disabled={
                    busy || isCompleted || !swapA || !swapB || swapA === swapB
                  }
                  onClick={handleRoundSwap}
                >
                  Swap Seats
                </button>
              </div>
              <p className="field-hint">
                Only unplayed seats on OPEN matches can swap; the server refuses a
                swap once either player has reported.
              </p>
              <div className="field">
                <label htmlFor="bye-player">Assign / Swap BYE</label>
                <select
                  id="bye-player"
                  value={byePlayerId}
                  onChange={(event) => setByePlayerId(event.target.value)}
                >
                  <option value="">Pick a player…</option>
                  {activeParticipants
                    .filter((p) => p.id !== byeParticipantId)
                    .map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.display_name}
                      </option>
                    ))}
                </select>
              </div>
              <div className="export-bar">
                <button
                  type="button"
                  className="btn"
                  disabled={busy || isCompleted || !byePlayerId}
                  onClick={handleBye}
                >
                  Assign / Swap BYE
                </button>
                {byeParticipantId && (
                  <span className="pill pill--bye">
                    BYE:{" "}
                    {participantMap.get(byeParticipantId)?.display_name ??
                      byeParticipantId}
                  </span>
                )}
              </div>
            </>
          )}
        </section>

        <section className="plate admin-panel" aria-label="Roster operations">
          <div className="section-head">
            <h3 className="eyebrow">Roster Ops</h3>
            <span className="pill">{activeParticipants.length} active</span>
          </div>
          <div className="name-form">
            <div className="field">
              <label htmlFor="late-join-name">Late Join</label>
              <input
                id="late-join-name"
                type="text"
                maxLength={24}
                value={lateJoinName}
                placeholder="Walk-up display name"
                onChange={(event) => setLateJoinName(event.target.value)}
              />
            </div>
            <p className="field-hint">
              Late join adds a player for the next round with 0 points and mints a
              single-use pass QR. Allowed in the lobby or during Swiss rounds only.
            </p>
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-primary"
                disabled={
                  busy || !lateJoinAllowed || lateJoinName.trim().length === 0
                }
                onClick={() => void handleLateJoin()}
              >
                Late Join
              </button>
            </div>
          </div>
          {participants.length === 0 ? (
            <p className="empty-state">
              No players on the roster yet — share the counter QR to open
              registration.
            </p>
          ) : (
            <div className="preset-cards" role="list" aria-label="Roster">
              {participants.map((participant) => (
                <div className="preset-card" role="listitem" key={participant.id}>
                  <div className="section-head">
                    <span className="display-name">
                      {participant.display_name}
                    </span>
                    <div className="chip-row">
                      {participant.status === "DROPPED" ? (
                        <span className="pill pill--muted">DROPPED</span>
                      ) : participant.id === byeParticipantId ? (
                        <span className="pill pill--bye">BYE</span>
                      ) : (
                        <span className="pill pill--live">ACTIVE</span>
                      )}
                      <span className="pill">Seed {participant.seed}</span>
                    </div>
                  </div>
                  {renamingId === participant.id ? (
                    <div className="name-form">
                      <div className="field">
                        <label htmlFor={"rename-" + participant.id}>
                          Rename display name
                        </label>
                        <input
                          id={"rename-" + participant.id}
                          type="text"
                          maxLength={24}
                          value={renameDraft}
                          onChange={(event) => setRenameDraft(event.target.value)}
                        />
                      </div>
                      <div className="export-bar">
                        <button
                          type="button"
                          className="btn btn-primary"
                          disabled={
                            busy || isCompleted || renameDraft.trim().length === 0
                          }
                          onClick={() => handleSaveRename(participant.id)}
                        >
                          Save Name
                        </button>
                        <button
                          type="button"
                          className="btn"
                          disabled={busy}
                          onClick={() => setRenamingId(null)}
                        >
                          Cancel
                        </button>
                      </div>
                    </div>
                  ) : (
                    <div className="export-bar">
                      <button
                        type="button"
                        className="btn"
                        disabled={busy || isCompleted}
                        onClick={() => {
                          setRenamingId(participant.id);
                          setRenameDraft(participant.display_name);
                        }}
                      >
                        Rename
                      </button>
                      {participant.status === "ACTIVE" ? (
                        <button
                          type="button"
                          className="btn btn-danger"
                          disabled={busy || isCompleted}
                          onClick={() => handleDrop(participant)}
                        >
                          Drop
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn"
                          disabled={busy || isCompleted}
                          onClick={() => handleReenter(participant)}
                        >
                          Re-enter
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn"
                        disabled={
                          busy || isCompleted || participant.status !== "ACTIVE"
                        }
                        onClick={() => void handleRecovery(participant)}
                      >
                        Recovery QR
                      </button>
                    </div>
                  )}
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
      {recovery && (
        <RecoveryQrModal
          recovery={recovery.recovery}
          participantName={recovery.participantName}
          onNotify={onNotify}
          onClose={() => setRecovery(null)}
          onMintReplacement={
            !preview && recovery.participantId
              ? handleMintReplacement
              : undefined
          }
        />
      )}
    </>
  );
}

export default AdminOpsDrawer;
