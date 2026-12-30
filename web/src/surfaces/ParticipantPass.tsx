import {
  Fragment,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type {
  FormEvent,
  KeyboardEvent as ReactKeyboardEvent,
  ReactNode,
} from "react";
import "./participant-pass.css";
import {
  ApiError,
  api,
  cancelSubmit,
  getJoinable,
  getSessionOrNull,
  getSnapshot,
  join,
  leave,
  reportMatch,
  subscribeTournament,
  type ConnectionState,
} from "../api";
import {
  COOKIE_BLOCKED_MESSAGE,
  COOKIE_DISCLOSURE,
  LEAVE_CLEAR_LABEL,
} from "../copy/cookieDisclosure";
import {
  applyRevisionSnapshot,
  type JoinableEvent,
  type MatchView,
  type Outcome,
  type RoundView,
  type SnapshotEnvelope,
  type TournamentSnapshot,
} from "../contracts";

/**
 * Surface 3 — Mobile Participant Pass (/t/:id/join and /join).
 *
 * Digital event-pass aesthetic: disclosure plate, name form, hero table card,
 * dual-confirm pair, reconnect banner and Leave / Clear Pass. All state is
 * in memory and re-fetched from the same-origin API through the browser's
 * HttpOnly session cookie; this module never touches any browser storage.
 */

const JOIN_NAME_TAKEN_MESSAGE =
  "That display name is already in use for this event — try another name.";
const JOIN_VALIDATION_MESSAGE =
  "That name can't be used — use 1–32 plain characters.";
const JOIN_CLOSED_FALLBACK =
  "This event isn't accepting players right now. Ask the organizer at the counter.";
const JOIN_GENERIC_MESSAGE =
  "Could not join right now — check your connection and try again.";
const ACTION_GENERIC_MESSAGE =
  "That didn't go through — check your connection and try again.";

export interface ParticipantPassProps {
  /** "event" renders /t/:id/join; "counter" renders the /join event picker. */
  mode?: "event" | "counter";
  /** Tournament id for event mode. */
  tournamentId?: string | null;
  /**
   * Storybook / unit-test fixture envelope. Its presence switches the pass
   * into preview mode: zero fetches, zero sockets, only this data.
   */
  previewSnapshot?: SnapshotEnvelope | null;
  /** Explicit preview switch for states that render without an envelope. */
  previewMode?: boolean;
  /** Counter-mode fixture: the open-event list from GET /api/joinable. */
  previewJoinable?: JoinableEvent[] | null;
  /** Fixture for the SSE pill and the reconnecting banner. */
  previewConnection?: ConnectionState;
  /** Storybook fixture: showcase the live pairing notification banner. */
  previewNotification?: {
    roundNumber: number;
    tableNumber?: number | null;
    opponentName?: string | null;
    bye?: boolean;
  } | null;
}

interface PairingNotice {
  title: string;
  body: string;
}

function buildPairingNotice(input: {
  roundNumber: number;
  tableNumber?: number | null;
  opponentName?: string | null;
  bye?: boolean;
}): PairingNotice {
  const round = input.roundNumber > 0 ? input.roundNumber : 1;
  if (input.bye) {
    return {
      title: `ROUND ${round} IS LIVE!`,
      body: "BYE THIS ROUND — auto win.",
    };
  }
  return {
    title: `ROUND ${round} IS LIVE!`,
    body: `Head to Table #${input.tableNumber ?? "—"} vs ${input.opponentName ?? "your opponent"}`,
  };
}

function MatchNotice({
  notice,
  onDismiss,
}: {
  notice: PairingNotice;
  onDismiss: () => void;
}) {
  return (
    <div className="match-notice" role="status" aria-live="polite">
      <span className="match-notice__burst" aria-hidden="true">
        !
      </span>
      <div className="match-notice__copy">
        <strong className="match-notice__title">{notice.title}</strong>
        <p className="match-notice__body">{notice.body}</p>
      </div>
      <button
        type="button"
        className="match-notice__close"
        aria-label="Dismiss match notification"
        onClick={onDismiss}
      >
        ✕
      </button>
    </div>
  );
}

function describeJoinError(error: unknown): string {
  if (ApiError.is(error)) {
    if (error.code === "NAME_TAKEN") return JOIN_NAME_TAKEN_MESSAGE;
    if (error.code === "COOKIE_BLOCKED" || error.code === "COOKIE_REQUIRED") {
      return COOKIE_BLOCKED_MESSAGE;
    }
    if (
      error.status === 400 ||
      error.status === 422 ||
      error.code === "VALIDATION_FAILED"
    ) {
      return JOIN_VALIDATION_MESSAGE;
    }
    if (error.status === 403 || error.status === 409) {
      return error.message.trim() || JOIN_CLOSED_FALLBACK;
    }
    if (error.status === 404) {
      return "This event could not be found — ask the organizer for the right QR.";
    }
    return error.message.trim() || JOIN_GENERIC_MESSAGE;
  }
  return JOIN_GENERIC_MESSAGE;
}

function describeActionError(error: unknown): string {
  if (ApiError.is(error)) {
    if (error.code === "DUPLICATE_SUBMISSION") {
      return "You've already reported this match — refreshing your pass.";
    }
    if (
      error.code === "STALE_REVISION" ||
      error.code === "MATCH_NOT_REPORTABLE"
    ) {
      return "This match changed just now — refreshing your pass. Check the result again.";
    }
    if (error.code === "NOT_SEATED") {
      return "You're no longer seated in this match.";
    }
    if (error.status === 401) {
      return "Your pass is no longer connected — tap Leave / Clear Pass, then join again.";
    }
    return error.message.trim() || ACTION_GENERIC_MESSAGE;
  }
  return ACTION_GENERIC_MESSAGE;
}

function needsRefresh(error: unknown): boolean {
  return (
    ApiError.is(error) &&
    (error.code === "STALE_REVISION" ||
      error.code === "MATCH_NOT_REPORTABLE" ||
      error.code === "DUPLICATE_SUBMISSION")
  );
}

type AlertPermission = "default" | "granted" | "denied" | "unsupported";

function currentAlertPermission(): AlertPermission {
  if (typeof Notification === "undefined") return "unsupported";
  const permission = Notification.permission;
  return permission === "granted" || permission === "denied" ? permission : "default";
}

function PassMasthead({
  chip,
  conn,
}: {
  chip: string;
  conn?: ConnectionState;
}) {
  return (
    <header className="masthead masthead--minimal pass-masthead">
      <div className="masthead-left">
        <a className="brand" href="/join">
          <h1>
            HOME<span>BRACKET</span>
          </h1>
        </a>
      </div>
      <div className="masthead-right">
        {conn ? (
          <span
            className={
              "pill " +
              (conn === "live"
                ? "pill--live"
                : conn === "reconnecting"
                  ? "pill--reconnecting"
                  : "pill--muted")
            }
            role="status"
          >
            <span aria-hidden="true">●</span>{" "}
            {conn === "live" ? "LIVE" : conn === "reconnecting" ? "RECONNECT" : "OFFLINE"}
          </span>
        ) : (
          <span className="pill pill--gold">{chip}</span>
        )}
      </div>
    </header>
  );
}

function DropBanner({ state }: { state: ConnectionState }) {
  return (
    <p className="reconnect-banner" role="alert">
      {state === "offline"
        ? "You're offline — reconnecting…"
        : "Wi-Fi hiccup — reconnecting…"}
    </p>
  );
}

function LeaveButton({
  onClick,
  disabled,
}: {
  onClick: () => void;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className="leave-button btn btn-leave full-width"
      onClick={onClick}
      disabled={disabled}
    >
      {LEAVE_CLEAR_LABEL}
    </button>
  );
}

/* ------------------------------------------------------------------ */
/* In-pass views: My Match / Standings                                 */
/* ------------------------------------------------------------------ */

type PassTab = "match" | "standings";

function formatStandingsPct(value: number): string {
  if (!Number.isFinite(value)) return "—";
  const percent = value <= 1 ? value * 100 : value;
  return `${(Math.round(percent * 10) / 10).toFixed(1)}%`;
}

function matchStatusLabel(status: MatchView["status"]): string {
  switch (status) {
    case "OPEN":
      return "LIVE";
    case "PENDING_CONFIRM":
      return "CONFIRM";
    case "DISPUTED":
      return "DISPUTED";
    case "CONFIRMED":
      return "FINAL";
    case "BYE":
      return "BYE";
    case "VOIDED":
      return "VOID";
    default:
      return "SOON";
  }
}

function roundStatusLabel(status: RoundView["status"]): string {
  return status === "ACTIVE" ? "LIVE" : status === "COMPLETED" ? "FINAL" : "UP NEXT";
}

function PassTabs({
  tab,
  rank,
  onChange,
}: {
  tab: PassTab;
  rank: number | null;
  onChange: (next: PassTab) => void;
}) {
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (
      event.key !== "ArrowLeft" &&
      event.key !== "ArrowRight" &&
      event.key !== "Home" &&
      event.key !== "End"
    ) {
      return;
    }
    event.preventDefault();
    const next: PassTab =
      event.key === "Home"
        ? "match"
        : event.key === "End"
          ? "standings"
          : tab === "match"
            ? "standings"
            : "match";
    onChange(next);
    event.currentTarget
      .querySelector<HTMLButtonElement>(`[data-testid="pass-tab-${next}"]`)
      ?.focus();
  };

  return (
    <div
      className="pass-tabs"
      role="tablist"
      aria-label="Player pass views"
      onKeyDown={handleKeyDown}
    >
      <button
        type="button"
        role="tab"
        id="pass-tab-match"
        data-testid="pass-tab-match"
        className={"pass-tab" + (tab === "match" ? " is-active" : "")}
        aria-selected={tab === "match"}
        aria-controls="pass-panel-match"
        tabIndex={tab === "match" ? 0 : -1}
        onClick={() => onChange("match")}
      >
        <span className="pass-tab__label">My Match</span>
      </button>
      <button
        type="button"
        role="tab"
        id="pass-tab-standings"
        data-testid="pass-tab-standings"
        className={"pass-tab" + (tab === "standings" ? " is-active" : "")}
        aria-selected={tab === "standings"}
        aria-controls="pass-panel-standings"
        tabIndex={tab === "standings" ? 0 : -1}
        onClick={() => onChange("standings")}
      >
        <span className="pass-tab__label">Standings</span>
        {rank !== null ? (
          <span className="pass-tab__rank" data-testid="pass-tab-rank">
            #{rank}
          </span>
        ) : null}
      </button>
    </div>
  );
}

function GlanceMatchCard({
  match,
  names,
  meId,
}: {
  match: MatchView;
  names: Map<string, string>;
  meId: string | null;
}) {
  const seats = [...match.seats].sort((a, b) => a.slot - b.slot);
  const isMine =
    meId !== null && seats.some((seat) => seat.participant_id === meId);
  const isBye = match.status === "BYE";

  const side = (
    seat: { slot: 0 | 1; participant_id: string },
    index: number,
  ) => {
    const won = match.winner_id === seat.participant_id;
    return (
      <span
        key={seat.participant_id}
        className={
          "pass-glance-match__player" +
          (index === 1 ? " pass-glance-match__player--right" : "") +
          (won ? " is-winner" : "")
        }
        data-winner={won ? "true" : undefined}
      >
        {names.get(seat.participant_id) ?? "TBD"}
        {won ? (
          <span className="pass-glance-match__win" aria-hidden="true">
            {" "}
            ✓
          </span>
        ) : null}
      </span>
    );
  };

  return (
    <article
      className={"pass-glance-match" + (isMine ? " is-mine" : "")}
      data-mine={isMine ? "true" : undefined}
    >
      <div className="pass-glance-match__meta">
        <span className="pass-glance-match__table">
          {isBye
            ? "BYE"
            : match.table_number != null
              ? `TABLE #${match.table_number}`
              : "TABLE —"}
        </span>
        {isMine ? <span className="pass-glance-match__you">YOURS</span> : null}
        <span
          className={
            "pass-glance-match__tag pass-glance-match__tag--" +
            match.status.toLowerCase()
          }
        >
          {matchStatusLabel(match.status)}
        </span>
      </div>
      <div className="pass-glance-match__players">
        {seats.length === 0 ? (
          <>
            <span className="pass-glance-match__player">TBD</span>
            <span className="pass-glance-match__vs" aria-hidden="true">
              vs
            </span>
            <span className="pass-glance-match__player pass-glance-match__player--right">
              TBD
            </span>
          </>
        ) : seats.length === 1 ? (
          side(seats[0]!, 0)
        ) : (
          <>
            {side(seats[0]!, 0)}
            <span className="pass-glance-match__vs" aria-hidden="true">
              vs
            </span>
            {side(seats[1]!, 1)}
          </>
        )}
      </div>
    </article>
  );
}

function StandingsTab({
  snapshot,
  participantId,
}: {
  snapshot: TournamentSnapshot | null;
  participantId: string | null;
}) {
  const standings = useMemo(
    () => [...(snapshot?.standings ?? [])].sort((a, b) => a.rank - b.rank),
    [snapshot],
  );
  const names = useMemo(() => {
    const map = new Map<string, string>();
    for (const entry of snapshot?.participants ?? []) {
      map.set(entry.id, entry.display_name);
    }
    return map;
  }, [snapshot]);

  const topCut = snapshot?.tournament.top_cut_size ?? null;
  const cutAt =
    topCut !== null && topCut > 0 && standings.length > topCut ? topCut : null;
  const currentRound = snapshot?.tournament.current_round ?? 0;
  const rounds = useMemo(
    () =>
      [...(snapshot?.rounds ?? [])]
        .filter((round) => round.matches.length > 0)
        .filter(
          (round) =>
            round.status === "ACTIVE" ||
            round.stage !== "SWISS" ||
            round.number === currentRound,
        )
        .sort((a, b) => a.number - b.number),
    [snapshot, currentRound],
  );

  return (
    <>
      <div className="pass-tab-card pass-standings-card">
        <div className="pass-section-head">
          <h2 id="pass-standings-heading" className="surface-title">
            Standings
          </h2>
          {standings.length > 0 ? (
            <span className="pill pill--gold">{standings.length} PLAYERS</span>
          ) : null}
        </div>
        {standings.length === 0 ? (
          <p className="pass-empty" role="status">
            Standings appear when Round 1 is shuffled.
          </p>
        ) : (
          <table
            className="pass-standings"
            data-testid="pass-standings"
            aria-labelledby="pass-standings-heading"
          >
            <caption className="sr-only">
              Live standings — rank, player, wins and losses, match points and
              OMW%.
            </caption>
            <thead>
              <tr>
                <th scope="col">#</th>
                <th scope="col">Player</th>
                <th scope="col">W-L</th>
                <th scope="col">Pts</th>
                <th scope="col">OMW%</th>
              </tr>
            </thead>
            <tbody>
              {standings.map((row, index) => {
                const isMe =
                  participantId !== null &&
                  row.participant_id === participantId;
                const cutAfter = cutAt !== null && index === cutAt - 1;
                return (
                  <Fragment key={row.participant_id}>
                    <tr
                      className={
                        "pass-standings__row" + (isMe ? " is-me" : "")
                      }
                      data-me={isMe ? "true" : undefined}
                    >
                      <td className="pass-standings__num">{row.rank}</td>
                      <td className="pass-standings__player">
                        <div className="pass-standings__player-inner">
                          <span className="pass-standings__name display-name">
                            {row.display_name}
                          </span>
                          {isMe ? (
                            <span className="pass-you-pill">YOU</span>
                          ) : null}
                        </div>
                      </td>
                      <td className="pass-standings__num">
                        {row.wins}-{row.losses}
                      </td>
                      <td className="pass-standings__num">
                        {row.match_points}
                      </td>
                      <td className="pass-standings__num">
                        {formatStandingsPct(row.omw_pct)}
                      </td>
                    </tr>
                    {cutAfter ? (
                      <tr
                        className="pass-standings__cut"
                        data-testid="pass-top-cut"
                      >
                        <td colSpan={5}>TOP {cutAt} CUT</td>
                      </tr>
                    ) : null}
                  </Fragment>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      <section
        className="pass-tab-card pass-glance"
        data-testid="pass-bracket-glance"
        aria-labelledby="pass-glance-heading"
      >
        <div className="pass-section-head">
          <h2 id="pass-glance-heading" className="surface-title">
            Bracket glance
          </h2>
          <span className="pill">READ ONLY</span>
        </div>
        {rounds.length === 0 ? (
          <p className="pass-empty" role="status">
            Pairings appear when a round starts.
          </p>
        ) : (
          rounds.map((round) => (
            <section
              key={round.id}
              className="pass-glance__round"
              aria-labelledby={`pass-glance-round-${round.number}`}
            >
              <h3
                id={`pass-glance-round-${round.number}`}
                className="pass-glance__round-head"
              >
                <span>ROUND {round.number}</span>
                {round.stage !== "SWISS" ? (
                  <span className="pass-glance__stage">
                    {round.stage === "TOP_CUT" ? "TOP CUT" : "ELIMINATION"}
                  </span>
                ) : (
                  <span className="pass-glance__stage pass-glance__stage--swiss">
                    SWISS
                  </span>
                )}
                <span className="pass-glance__round-status">
                  {roundStatusLabel(round.status)}
                </span>
              </h3>
              <div className="pass-glance__matches">
                {[...round.matches]
                  .sort((a, b) => a.match_index - b.match_index)
                  .map((match) => (
                    <GlanceMatchCard
                      key={match.id}
                      match={match}
                      names={names}
                      meId={participantId}
                    />
                  ))}
              </div>
            </section>
          ))
        )}
      </section>
    </>
  );
}

/* ------------------------------------------------------------------ */
/* Event pass (/t/:id/join)                                            */
/* ------------------------------------------------------------------ */

function EventPass({
  tournamentId = null,
  previewSnapshot,
  previewMode = false,
  previewConnection,
  previewNotification = null,
}: ParticipantPassProps) {
  const preview = previewMode || previewSnapshot !== undefined;

  const [envelope, setEnvelope] = useState<SnapshotEnvelope | null>(() =>
    preview ? previewSnapshot ?? null : null,
  );
  const [conn, setConn] = useState<ConnectionState>(() =>
    preview ? previewConnection ?? "live" : "reconnecting",
  );
  const [drop, setDrop] = useState<ConnectionState | null>(() =>
    preview && previewConnection && previewConnection !== "live"
      ? previewConnection
      : null,
  );
  const wasLiveRef = useRef(preview && (previewConnection ?? "live") === "live");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [joinError, setJoinError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [name, setName] = useState("");
  const [reloadKey, setReloadKey] = useState(0);
  const [confirmLeave, setConfirmLeave] = useState(false);
  const [tab, setTab] = useState<PassTab>("match");
  const expiredSessionRef = useRef<string | null>(null);
  const [matchToast, setMatchToast] = useState<PairingNotice | null>(() =>
    previewNotification ? buildPairingNotice(previewNotification) : null,
  );
  const [alertPermission, setAlertPermission] = useState<AlertPermission>(() =>
    preview ? "default" : currentAlertPermission(),
  );
  const previousPairingRef = useRef<{
    state: string | null;
    round: number;
    matchId: string | null;
  }>({ state: null, round: 0, matchId: null });

  /* Preview fixtures never fetch or open a socket. */
  useEffect(() => {
    if (!preview) return;
    setEnvelope(previewSnapshot ?? null);
    const next = previewConnection ?? "live";
    setConn(next);
    setDrop(next !== "live" ? next : null);
    wasLiveRef.current = next === "live";
  }, [preview, previewSnapshot, previewConnection]);

  const refresh = useCallback(async (): Promise<boolean> => {
    if (preview || !tournamentId) return false;
    try {
      const next = await getSnapshot(tournamentId);
      setEnvelope((previous) => applyRevisionSnapshot(previous, next));
      setLoadError(null);
      return true;
    } catch {
      setLoadError(
        "Could not reach this event — check your connection and try again.",
      );
      return false;
    }
  }, [preview, tournamentId]);

  /* Live data: one shared SSE subscription plus an authoritative snapshot
     read. Reconnects resync through subscribeTournament — never by joining
     the participant again on the player's behalf. */
  useEffect(() => {
    if (preview || !tournamentId) return;
    let cancelled = false;
    const apply = (next: SnapshotEnvelope) => {
      if (!cancelled) {
        setEnvelope((previous) => applyRevisionSnapshot(previous, next));
      }
    };
    const subscription = subscribeTournament(tournamentId, {
      onSnapshot: apply,
      onCompleted: () => {
        void refresh();
      },
      onStateChange: (state) => {
        if (cancelled) return;
        setConn(state);
        if (state === "live") {
          wasLiveRef.current = true;
          setDrop(null);
        } else if (wasLiveRef.current) {
          setDrop(state);
        }
      },
    });
    void refresh();
    return () => {
      cancelled = true;
      subscription.close();
    };
  }, [preview, tournamentId, refresh, reloadKey]);

  const snapshot = envelope?.snapshot ?? null;
  const me = envelope?.me ?? null;
  const tournament = snapshot?.tournament ?? null;
  const names = useMemo(() => {
    const map = new Map<string, string>();
    for (const participant of snapshot?.participants ?? []) {
      map.set(participant.id, participant.display_name);
    }
    return map;
  }, [snapshot]);

  /* Live match pairing notification: LOBBY -> IN_PROGRESS, or a new round's
     pairing arrives over SSE. Never fires for preview fixtures. */
  useEffect(() => {
    if (preview) return;
    const pairingMatch = me?.current_match ?? null;
    const round =
      me?.current_round?.number ?? pairingMatch?.round_number ?? tournament?.current_round ?? 0;
    const isBye = Boolean(me?.bye) || pairingMatch?.status === "BYE";
    const current = {
      state: tournament?.state ?? null,
      round,
      matchId: pairingMatch?.id ?? null,
    };
    const previous = previousPairingRef.current;
    previousPairingRef.current = current;
    if (previous.state === null) return;
    if (!tournament || tournament.state !== "IN_PROGRESS") return;
    if (!pairingMatch && !isBye) return;
    const enteredLive = previous.state === "LOBBY" && tournament.state === "IN_PROGRESS";
    const nextRound = round > previous.round;
    if (!enteredLive && !nextRound) return;
    if (!enteredLive && !nextRound && previous.matchId === current.matchId) return;

    const opponentSeat = pairingMatch?.seats.find(
      (seat) => seat.participant_id !== me?.participant.id,
    );
    const opponentName = opponentSeat ? names.get(opponentSeat.participant_id) ?? "Opponent" : "Opponent";
    const notice = buildPairingNotice({
      roundNumber: round,
      tableNumber: pairingMatch?.table_number ?? null,
      opponentName,
      bye: isBye,
    });
    setMatchToast(notice);

    if (typeof navigator !== "undefined") {
      try {
        const vibration = navigator as Navigator & {
          vibrate?: (pattern: number | number[]) => boolean;
        };
        vibration.vibrate?.([120, 60, 120]);
      } catch {
        /* haptics are a bonus, never a blocker */
      }
    }
    if (typeof Notification !== "undefined" && Notification.permission === "granted") {
      try {
        new Notification("HomeBracket: Round " + (round || 1) + " is live!", {
          body: isBye
            ? "BYE THIS ROUND — Auto Win!"
            : `Table #${pairingMatch?.table_number ?? "—"} vs ${opponentName}`,
        });
      } catch {
        /* the in-app banner is the primary alert */
      }
    }
  }, [preview, tournament, me, names]);

  const enableMatchAlerts = useCallback(async () => {
    if (typeof Notification === "undefined") {
      setAlertPermission("unsupported");
      return;
    }
    try {
      const permission = await Notification.requestPermission();
      setAlertPermission(
        permission === "granted" || permission === "denied" ? permission : "default",
      );
    } catch {
      setAlertPermission("denied");
    }
  }, []);

  /* Completed event: the browser still holds a dead session cookie. Ask the
     server to expire it once (never in preview mode, never twice). */
  useEffect(() => {
    if (preview) return;
    if (!tournament || tournament.state !== "COMPLETED") return;
    if (me === null) return;
    if (expiredSessionRef.current === tournament.id) return;
    expiredSessionRef.current = tournament.id;
    void api.participant.expireSession(tournament.id).catch(() => {
      /* The completed view already tells the player their pass has expired. */
    });
  }, [preview, tournament, me]);

  const handleLeave = async () => {
    if (busy) return;
    setActionError(null);
    if (preview) {
      setEnvelope((prev) => (prev ? { ...prev, me: null } : prev));
      setName("");
      setJoinError(null);
      return;
    }
    if (!tournamentId) return;
    setBusy(true);
    try {
      await leave(tournamentId);
      setEnvelope((prev) => (prev ? { ...prev, me: null } : prev));
      setName("");
      setJoinError(null);
      setActionError(null);
    } catch (error) {
      if (ApiError.is(error) && (error.status === 401 || error.status === 404)) {
        setEnvelope((prev) => (prev ? { ...prev, me: null } : prev));
        setName("");
      } else {
        setActionError(describeActionError(error));
      }
    } finally {
      setBusy(false);
    }
  };

  /* Two-step inline confirmation: tap Leave / Clear Pass, then confirm. */
  const leaveControl = confirmLeave ? (
    <div
      className="leave-confirm"
      role="group"
      aria-label="Confirm Leave Pass"
    >
      <p className="pass-hint">Confirm Leave Pass?</p>
      <div className="dual-confirm">
        <button
          type="button"
          className="btn btn-danger"
          disabled={busy}
          onClick={() => {
            setConfirmLeave(false);
            void handleLeave();
          }}
        >
          Yes, clear my pass
        </button>
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => setConfirmLeave(false)}
        >
          Cancel
        </button>
      </div>
    </div>
  ) : (
    <LeaveButton onClick={() => setConfirmLeave(true)} disabled={busy} />
  );

  const handleJoin = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy || !tournamentId) return;
    const trimmed = name.trim().replace(/\s+/g, " ");
    if (trimmed.length === 0) {
      setJoinError("Enter a display name to join.");
      return;
    }
    setJoinError(null);
    if (preview) return;
    setBusy(true);
    try {
      await join(tournamentId, trimmed);
      // The browser may have dropped Set-Cookie: confirm the pass survived
      // before showing the joined view, and explain plainly when it did not.
      const session = await getSessionOrNull(tournamentId);
      if (!session) {
        setJoinError(COOKIE_BLOCKED_MESSAGE);
        return;
      }
      await refresh();
      setEnvelope((prev) => {
        if (!prev || prev.me) return prev;
        return { ...prev, me: session };
      });
      // This page opened its SSE stream before the participant cookie existed,
      // so the server-side stream still has me=null. Re-open the stream now that
      // the HttpOnly session cookie is set; otherwise the next broadcast would
      // replace the joined pass with the join form (me:null).
      setReloadKey((key) => key + 1);
    } catch (error) {
      setJoinError(describeJoinError(error));
    } finally {
      setBusy(false);
    }
  };

  const runReport = async (outcome: Outcome) => {
    if (busy || !tournamentId || !me?.current_match) return;
    setActionError(null);
    const match = me.current_match;
    if (preview) {
      setEnvelope((prev) => {
        if (!prev?.me?.current_match) return prev;
        const current = prev.me.current_match;
        return {
          ...prev,
          me: {
            ...prev.me,
            current_match: {
              ...current,
              status: "PENDING_CONFIRM",
              submission_count: Math.min(2, current.submission_count + 1),
              my_submission: {
                participant_id: prev.me.participant.id,
                outcome,
                submitted_at: Date.now(),
              },
            },
          },
        };
      });
      return;
    }
    setBusy(true);
    try {
      await reportMatch(tournamentId, match.id, outcome);
      await refresh();
    } catch (error) {
      setActionError(describeActionError(error));
      if (needsRefresh(error)) await refresh();
    } finally {
      setBusy(false);
    }
  };

  const runCancel = async () => {
    if (busy || !tournamentId || !me?.current_match) return;
    setActionError(null);
    const match = me.current_match;
    if (preview) {
      setEnvelope((prev) => {
        if (!prev?.me?.current_match) return prev;
        const current = prev.me.current_match;
        return {
          ...prev,
          me: {
            ...prev.me,
            current_match: {
              ...current,
              status: "OPEN",
              submission_count: Math.max(0, current.submission_count - 1),
              my_submission: null,
            },
          },
        };
      });
      return;
    }
    setBusy(true);
    try {
      await cancelSubmit(tournamentId, match.id);
      await refresh();
    } catch (error) {
      setActionError(describeActionError(error));
      if (needsRefresh(error)) await refresh();
    } finally {
      setBusy(false);
    }
  };

  /* ---- Loading / error ------------------------------------------- */
  if (!tournament) {
    return (
      <div className="participant-pass pass-shell">
        <PassMasthead chip="EVENT PASS" />
        {loadError ? (
          <div className="error-state" role="alert">
            <p>{loadError}</p>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => {
                setLoadError(null);
                setReloadKey((key) => key + 1);
              }}
            >
              Try again
            </button>
            <a className="btn btn-ghost" href="/join">
              Pick another event
            </a>
          </div>
        ) : (
          <div className="loading-state" role="status">
            <p>LOADING YOUR PASS…</p>
          </div>
        )}
      </div>
    );
  }

  const participantId = me?.participant.id ?? null;
  const myRank =
    participantId === null
      ? null
      : (snapshot?.standings.find(
          (row) => row.participant_id === participantId,
        )?.rank ?? null);

  /* One in-pass shell for every checked-in state: compact pass header,
     the two-tab bar, and both panels. The player never leaves the pass. */
  const joinedPass = (chip: string, matchContent: ReactNode) => (
    <div className="participant-pass pass-shell">
      <PassMasthead chip={chip} conn={conn} />
      <PassTabs tab={tab} rank={myRank} onChange={setTab} />
      {drop ? <DropBanner state={drop} /> : null}
      <div
        className="pass-panel"
        role="tabpanel"
        id="pass-panel-match"
        aria-labelledby="pass-tab-match"
        data-testid="pass-panel-match"
        hidden={tab !== "match"}
      >
        {matchToast ? (
          <MatchNotice
            notice={matchToast}
            onDismiss={() => setMatchToast(null)}
          />
        ) : null}
        {matchContent}
      </div>
      <div
        className="pass-panel"
        role="tabpanel"
        id="pass-panel-standings"
        aria-labelledby="pass-tab-standings"
        data-testid="pass-panel-standings"
        hidden={tab !== "standings"}
      >
        <StandingsTab snapshot={snapshot} participantId={participantId} />
      </div>
    </div>
  );

  /* ---- Completed: champion + personal final record --------------- */
  if (tournament.state === "COMPLETED") {
    const champion =
      snapshot?.standings.find((row) => row.rank === 1) ??
      snapshot?.standings[0] ??
      null;
    const mine = me
      ? snapshot?.standings.find(
          (row) => row.participant_id === me.participant.id,
        ) ?? null
      : null;
    return joinedPass(
      "FINAL RESULT",
      <section className="pass-card" aria-labelledby="pass-complete-heading">
        <div className="pass-status-row">
          <span className="round-pill">FINAL</span>
        </div>
        <span className="stamp">CHAMPION</span>
        <h1 id="pass-complete-heading" className="surface-title">
          {champion ? champion.display_name : tournament.name}
        </h1>
        <p className="pass-reason">
          {champion ? "Tournament champion" : "Tournament complete"}
        </p>
        {mine ? (
          <div
            className="opponent-plate"
            role="group"
            aria-label="Your final result"
          >
            <span>
              <strong>Final rank #{mine.rank}</strong> · W-L {mine.wins}-
              {mine.losses} · Pts {mine.match_points} · OMW%{" "}
              {mine.omw_pct.toFixed(1)}
            </span>
          </div>
        ) : null}
        <p className="pass-hint">Pass expired — this browser is disconnected.</p>
        <button
          type="button"
          className="btn btn-primary full-width pass-final-standings"
          data-testid="view-final-standings"
          aria-controls="pass-panel-standings"
          onClick={() => setTab("standings")}
        >
          View Final Standings
        </button>
        {me ? leaveControl : null}
        {actionError ? (
          <p className="field-error" role="alert">
            {actionError}
          </p>
        ) : null}
      </section>,
    );
  }

  /* ---- Unjoined: canonical disclosure above the join form -------- */
  if (me === null) {
    return (
      <div className="participant-pass pass-shell" style={{ gap: 12 }}>
        <PassMasthead chip="EVENT PASS" />
        {drop ? <DropBanner state={drop} /> : null}
        <section
          className="disclosure-card"
          id="cookie-disclosure"
          data-testid="cookie-disclosure"
          aria-labelledby="cookie-disclosure-title"
          style={{ padding: "12px 14px", gap: 8 }}
        >
          <span className="eyebrow">{tournament.name}</span>
          <h2
            id="cookie-disclosure-title"
            style={{ fontSize: "clamp(20px, 6vw, 32px)", lineHeight: 1.04 }}
          >
            {COOKIE_DISCLOSURE.title}
          </h2>
          <p
            style={{
              fontSize: "clamp(13.5px, 3.4vw, 16px)",
              lineHeight: 1.36,
            }}
          >
            {COOKIE_DISCLOSURE.body}
          </p>
          <a className="privacy-link" href={COOKIE_DISCLOSURE.link.href}>
            {COOKIE_DISCLOSURE.link.label}
          </a>
        </section>
        <form
          className="join-form"
          onSubmit={handleJoin}
          noValidate
          style={{ padding: "12px 14px", gap: 8 }}
        >
          <h2
            className="surface-title"
            style={{ fontSize: "clamp(22px, 5.6vw, 36px)", lineHeight: 1 }}
          >
            Join this event
          </h2>
          <div className="field">
            <label htmlFor="pass-display-name">Display name</label>
            <input
              id="pass-display-name"
              name="display_name"
              type="text"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                if (joinError) setJoinError(null);
              }}
              maxLength={32}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="e.g. PixelWizard"
              aria-describedby="cookie-disclosure"
              required
            />
          </div>
          {joinError ? (
            <p className="field-error" role="alert">
              {joinError}
            </p>
          ) : null}
          <button
            type="submit"
            className="join-submit btn btn-primary full-width"
            data-testid="join-submit"
            aria-describedby="cookie-disclosure"
            aria-busy={busy}
            disabled={busy}
          >
            {COOKIE_DISCLOSURE.buttonLabel}
          </button>
        </form>
      </div>
    );
  }

  /* ---- Joined pass ----------------------------------------------- */
  const participant = me.participant;
  const displayName = participant.display_name;
  const activeCount = (snapshot?.participants ?? []).filter(
    (row) => row.status !== "DROPPED",
  ).length;
  const currentMatch = me.current_match;
  const roundNumber =
    me.current_round?.number ??
    currentMatch?.round_number ??
    tournament.current_round;
  const roundCount = tournament.round_count;
  const roundLabel =
    roundNumber > 0
      ? `ROUND ${roundNumber}${roundCount > 0 ? `/${roundCount}` : ""}`
      : `ROUND 1${roundCount > 0 ? `/${roundCount}` : ""}`;
  const actionErrorNode = actionError ? (
    <p className="field-error" role="alert">
      {actionError}
    </p>
  ) : null;
  const statusRow = (label: string) => (
    <div className="pass-status-row">
      <span className="round-pill">{label}</span>
    </div>
  );

  const footer = () => (
    <div className="pass-footer-row">
      <div className="pass-footer-row__actions">
        {leaveControl}
      </div>
      <a
        className="privacy-link pass-footer-privacy"
        href={COOKIE_DISCLOSURE.link.href}
      >
        {COOKIE_DISCLOSURE.link.label}
      </a>
    </div>
  );

  if (participant.status === "DROPPED") {
    return joinedPass(
      "EVENT PASS",
      <section className="pass-card" aria-labelledby="pass-dropped-heading">
        {statusRow(roundLabel)}
        <span className="stamp">DROPPED</span>
        <h1 id="pass-dropped-heading" className="surface-title">
          You are no longer paired
        </h1>
        <p className="pass-name display-name">{displayName}</p>
        <p className="pass-reason">
          Dropped by the organizer — ask the counter to re-enter.
        </p>
        {actionErrorNode}
        {footer()}
      </section>,
    );
  }

  if (tournament.state === "LOBBY") {
    return joinedPass(
      "EVENT PASS",
      <section className="pass-card" aria-labelledby="pass-checked-in">
        {statusRow("LOBBY")}
        <span className="stamp">CHECKED IN</span>
        <h1 id="pass-checked-in" className="surface-title">
          CHECKED IN
        </h1>
        <p className="pass-name display-name">{displayName}</p>
        <p className="pass-reason">
          Waiting for Round 1 · {activeCount} checked in
        </p>
        <div className="pass-alerts">
          {alertPermission === "granted" ? (
            <span className="pill pill--live">Match Alerts On</span>
          ) : alertPermission === "denied" ? (
            <span className="pill pill--muted">Notifications blocked in this browser</span>
          ) : alertPermission === "unsupported" ? null : (
            <button
              type="button"
              className="btn"
              onClick={() => void enableMatchAlerts()}
            >
              Enable Match Alerts
            </button>
          )}
        </div>
        {actionErrorNode}
        {footer()}
      </section>,
    );
  }

  /* ---- BYE this round -------------------------------------------- */
  const isBye = me.bye || currentMatch?.status === "BYE";
  if (isBye) {
    return joinedPass(
      "EVENT PASS",
      <section className="pass-card" aria-labelledby="pass-bye-heading">
        {statusRow(roundLabel)}
        <div className="pass-hero" style={{ background: "var(--gold)" }}>
          <span className="stamp">BYE</span>
          <h1 id="pass-bye-heading" className="surface-title">
            BYE THIS ROUND
          </h1>
          <p className="pass-name display-name">{displayName}</p>
          <div className="bye-plate">Auto win — enjoy the break.</div>
        </div>
        {actionErrorNode}
        {footer()}
      </section>,
    );
  }

  /* ---- In progress, waiting for the next pairing (late join) ----- */
  if (!currentMatch) {
    const entryRound = participant.entry_round;
    const waitingText =
      entryRound > tournament.current_round
        ? `Checked in for Round ${entryRound}.`
        : "Standing by for the next pairing.";
    return joinedPass(
      "EVENT PASS",
      <section className="pass-card" aria-labelledby="pass-waiting-heading">
        {statusRow(roundLabel)}
        <span className="stamp">STANDING BY</span>
        <h1 id="pass-waiting-heading" className="surface-title">
          Waiting for the next round
        </h1>
        <p className="pass-name display-name">{displayName}</p>
        <p className="pass-reason">{waitingText}</p>
        {actionErrorNode}
        {footer()}
      </section>,
    );
  }

  /* ---- Active match: hero table + dual confirm ------------------- */
  const match = currentMatch;
  const opponentSeat = match.seats.find(
    (seat) => seat.participant_id !== participant.id,
  );
  const opponentName =
    (opponentSeat ? names.get(opponentSeat.participant_id) : undefined) ??
    "Opponent";
  const mySubmitted =
    match.my_submission !== null &&
    match.my_submission.participant_id === participant.id;

  const reportButtons = (disabled: boolean, describedBy?: string) => (
    <div
      className="dual-confirm"
      role="group"
      aria-label="Report the winner"
      aria-describedby={describedBy}
    >
      <button
        type="button"
        className="btn btn-confirm btn-confirm--win"
        onClick={() => void runReport("WIN")}
        disabled={disabled}
        aria-describedby={describedBy}
      >
        I WON
      </button>
      <button
        type="button"
        className="btn btn-confirm btn-confirm--loss"
        onClick={() => void runReport("LOSS")}
        disabled={disabled}
        aria-describedby={describedBy}
      >
        {opponentName} WON
      </button>
    </div>
  );

  let actionArea: ReactNode;
  if (match.status === "OPEN") {
    actionArea = (
      <>
        <h2 className="surface-title">Did you win?</h2>
        <p className="pass-hint">Your opponent will confirm the same winner.</p>
        {reportButtons(busy)}
      </>
    );
  } else if (match.status === "PENDING_CONFIRM") {
    if (mySubmitted) {
      const myOutcomeLabel =
        match.my_submission?.outcome === "WIN"
          ? "a win"
          : `${opponentName} won`;
      actionArea = (
        <>
          <div
            className="pass-wait"
            role="status"
            id="pass-waiting-reason"
            aria-live="polite"
          >
            <p className="surface-title">
              Waiting for {opponentName} to confirm (1/2)
            </p>
            <p className="pass-hint">You reported {myOutcomeLabel}.</p>
          </div>
          {reportButtons(true, "pass-waiting-reason")}
          <button
            type="button"
            className="cancel-vote"
            onClick={() => void runCancel()}
            disabled={busy}
          >
            Cancel my report
          </button>
        </>
      );
    } else {
      actionArea = (
        <>
          <h2 className="surface-title">
            Opponent reported — tap to confirm your result
          </h2>
          {reportButtons(busy)}
        </>
      );
    }
  } else if (match.status === "DISPUTED") {
    actionArea = (
      <>
        <div
          className="dispute-banner"
          role="alert"
          style={{ background: "var(--pink)" }}
        >
          <strong>MISMATCH</strong> — organizer will resolve.
        </div>
      </>
    );
  } else if (match.status === "CONFIRMED") {
    const winnerId = match.winner_id;
    const iWon = winnerId === participant.id;
    const winnerName = winnerId ? names.get(winnerId) ?? null : null;
    const resultText = iWon
      ? "Your result is confirmed."
      : winnerName
        ? `${winnerName} took this one.`
        : "This result is confirmed.";
    actionArea = (
      <div
        className="pass-receipt"
        role="status"
        style={{
          background: "var(--win)",
          border: "var(--line)",
          borderRadius: "var(--radius)",
          boxShadow: "var(--chip)",
          padding: "12px 14px",
          fontWeight: 700,
          textAlign: "center",
          display: "flex",
          flexDirection: "column",
          gap: "8px",
          alignItems: "center",
        }}
      >
        <span className="stamp">{iWon ? "WIN!" : "FINAL"}</span>
        <p>{resultText}</p>
      </div>
    );
  } else if (match.status === "SCHEDULED") {
    actionArea = (
      <div className="pass-wait" role="status">
        <p className="pass-wait-title">
          Reporting opens when the round starts.
        </p>
      </div>
    );
  } else {
    actionArea = (
      <div className="pass-wait" role="status">
        <p className="pass-wait-title">
          This match is not open for reporting.
        </p>
      </div>
    );
  }

  return joinedPass(
    "EVENT PASS",
    <section className="pass-card" aria-labelledby="pass-match-heading">
      {statusRow(roundLabel)}
      <h1 id="pass-match-heading" className="sr-only">
        Your match
      </h1>
      <p className="pass-name display-name">{displayName}</p>
      <div className="pass-hero">
        <p className="pass-hero-label">YOUR TABLE</p>
        <div className="hero-table-number">
          <span className="sr-only">Table </span>
          <span aria-hidden="true">#</span>
          {match.table_number ?? "—"}
        </div>
        <p className="opponent-plate">
          vs <strong className="opponent-name">{opponentName}</strong>
        </p>
      </div>
      {actionArea}
      {actionErrorNode}
      {footer()}
    </section>,
  );
}

/* ------------------------------------------------------------------ */
/* Front counter (/join)                                               */
/* ------------------------------------------------------------------ */

function CounterPass({
  previewMode = false,
  previewJoinable,
  previewSnapshot,
  previewConnection,
}: ParticipantPassProps) {
  const preview =
    previewMode ||
    previewJoinable !== undefined ||
    previewSnapshot !== undefined;
  const [events, setEvents] = useState<JoinableEvent[] | null>(() =>
    preview ? previewJoinable ?? [] : null,
  );
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    if (preview) {
      setEvents(previewJoinable ?? []);
      return;
    }
    let cancelled = false;
    setLoadError(null);
    getJoinable()
      .then((response) => {
        if (!cancelled) {
          setEvents(Array.isArray(response.events) ? response.events : []);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setLoadError(
            "Could not check which events are open — try again or ask the organizer.",
          );
        }
      });
    return () => {
      cancelled = true;
    };
  }, [preview, previewJoinable, reloadKey]);

  if (events !== null && events.length === 1) {
    const only = events[0]!;
    return (
      <EventPass
        mode="event"
        tournamentId={only.id}
        previewMode={preview}
        previewSnapshot={preview ? previewSnapshot : undefined}
        previewConnection={previewConnection}
      />
    );
  }

  return (
    <div className="participant-pass pass-shell">
      <PassMasthead chip="FRONT COUNTER" />
      {loadError ? (
        <div className="error-state" role="alert">
          <p>{loadError}</p>
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => {
              setLoadError(null);
              setReloadKey((key) => key + 1);
            }}
          >
            Try again
          </button>
          <a className="btn btn-ghost" href="/tv">
            Watch the shop TV
          </a>
        </div>
      ) : events === null ? (
        <div className="loading-state" role="status">
          <p>CHECKING WHICH EVENTS ARE OPEN…</p>
        </div>
      ) : events.length === 0 ? (
        <section className="pass-card" role="status" aria-labelledby="pass-no-events">
          <span className="eyebrow">Front Counter Check-In</span>
          <h1 id="pass-no-events" className="surface-title">
            No event open for check-in right now
          </h1>
          <p className="pass-hint">Nothing open for check-in yet.</p>
          <a className="btn btn-primary full-width" href="/tv">
            See what's on the shop TV
          </a>
          <a className="btn btn-ghost full-width" href="/privacy">
            How we handle your data
          </a>
        </section>
      ) : (
        <>
          <section
            className="disclosure-card"
            id="cookie-disclosure"
            data-testid="cookie-disclosure"
            aria-labelledby="cookie-disclosure-title"
          >
            <span className="eyebrow">Front Counter</span>
            <h2 id="cookie-disclosure-title">{COOKIE_DISCLOSURE.title}</h2>
            <p>{COOKIE_DISCLOSURE.body}</p>
            <a className="privacy-link" href={COOKIE_DISCLOSURE.link.href}>
              {COOKIE_DISCLOSURE.link.label}
            </a>
          </section>
          <section className="pass-card" aria-labelledby="pass-pick-event">
            <span className="eyebrow">Front Counter Check-In</span>
            <h1 id="pass-pick-event" className="surface-title">
              Pick your event
            </h1>
            <div className="join-events">
              {events.map((event) => (
                <a
                  key={event.id}
                  className="join-event-row event-choice"
                  href={`/t/${encodeURIComponent(event.id)}/join`}
                >
                  <span>
                    <span className="display-name">{event.name}</span>
                    {event.series_tag ? (
                      <span className="pass-hint"> · {event.series_tag}</span>
                    ) : null}
                  </span>
                  <span className="pill pill--gold">
                    {event.state === "LOBBY" ? "LOBBY" : "LIVE"} ·{" "}
                    {event.participant_count} PLAYERS
                  </span>
                </a>
              ))}
            </div>
          </section>
        </>
      )}
    </div>
  );
}

export function ParticipantPass(props: ParticipantPassProps) {
  if ((props.mode ?? "event") === "counter") {
    return <CounterPass {...props} />;
  }
  return <EventPass {...props} />;
}

export default ParticipantPass;
