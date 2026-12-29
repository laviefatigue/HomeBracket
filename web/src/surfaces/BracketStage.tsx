import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import {
  eventJoinQrUrl,
  getSnapshot,
  getTvSnapshot,
  subscribeTournament,
  subscribeTv,
  type ConnectionState,
  type SseHandlers,
} from "../api";
import type {
  MatchView,
  ParticipantView,
  RoundView,
  SnapshotEnvelope,
  TournamentFormat,
  TournamentSnapshot,
} from "../contracts";
import { CARD_TABLEAUS, MatchCard } from "../components/MatchCard";
import { LocalQr } from "../components/LocalQr";
import { StandingsDrawer } from "../components/StandingsDrawer";
import {
  COLUMN_GAP,
  ROUND_COLUMN_WIDTH,
  computeBracketLayout,
  type BracketColumn,
} from "../layout/bracketLayout";

/**
 * Surface 1 — the living bracket stage.
 *
 * /t/:id/display (org-free cast view), Present Mode, and the embedded stage
 * inside AppWorkspace all share this surface. It is display-only for players;
 * when the organizer is unlocked AppWorkspace injects callbacks so the stage
 * becomes the place where every state change happens:
 *   LOBBY        -> full-bleed split Check-In stage (giant Join QR + live roster)
 *   IN_PROGRESS  -> shuffle burst + full-bleed bracket + right Match Inspector
 *   COMPLETED    -> champion banner above the final bracket
 */

export const BACKPLATES = [
  "01-studio-paper",
  "02-spiderverse-tavern",
  "03-comic-splash",
] as const;
export type BackplateId = (typeof BACKPLATES)[number];

const BACKPLATE_LABELS: Record<BackplateId, string> = {
  "01-studio-paper": "01 · Studio Paper",
  "02-spiderverse-tavern": "02 · Spiderverse Tavern",
  "03-comic-splash": "03 · Comic Splash",
};

/** Round-column header row height (52px header plate + 16px breathing gap). */
const STAGE_HEADER_ROW = 68;
const CHAMPION_PLAQUE_HALF = 90;

const CONNECTION_LABELS: Record<ConnectionState, string> = {
  live: "LIVE",
  reconnecting: "RECONNECTING",
  offline: "OFFLINE",
};

export interface BracketStageProps {
  /** "stage" renders /t/:id (or /t/:id/display); "tv" follows the pinned event. */
  mode?: "stage" | "tv";
  /** Tournament id for stage mode. TV mode takes the pinned id from SSE. */
  tournamentId?: string | null;
  /**
   * Storybook / unit-test fixture. When provided the surface makes ZERO
   * network calls and renders purely from this snapshot.
   */
  previewSnapshot?: TournamentSnapshot | null;
  /**
   * AppWorkspace-controlled snapshot. Presence disables this surface's own
   * fetch/SSE so the workspace owns one stream per selected tournament.
   */
  controlledSnapshot?: TournamentSnapshot | null;
  /** Live connection state shown when controlled by AppWorkspace. */
  connectionState?: ConnectionState;
  /** Overrides the default backplate (paper for stage, tavern for tv). */
  initialBackplate?: BackplateId;
  /** Storybook / test fixture: render this match's detail popover open. */
  initialOpenMatchId?: string | null;
  /** Strip organizer controls (Standings/backplate/clock) for cast views. */
  hideChrome?: boolean;
  /** Also hide the minimal title masthead (AppWorkspace supplies its own). */
  hideMasthead?: boolean;
  /** Render the inner landmark as a <div> when nested inside AppWorkspace's <main>. */
  embedded?: boolean;
  /** Organizer is unlocked: lobby start, player actions, match inspector. */
  organizer?: boolean;
  busy?: boolean;
  onStartRound?: () => void;
  onRenameParticipant?: (participant: ParticipantView) => void;
  onRecoverParticipant?: (participant: ParticipantView) => void;
  onDropParticipant?: (participant: ParticipantView) => void;
  onCounterAdd?: () => void;
  /** Demo mode only: mint a seeded walk-in participant from the Lobby header. */
  onDemoWalkIn?: () => void;
  onMatchSelect?: (match: MatchView) => void;
  selectedMatchId?: string | null;
  onRunAgain?: () => void;
  onExport?: () => void;
  previewJoinUrl?: string;
  /** Storybook fixture: force a shuffle burst overlay for visual review. */
  previewShuffleRound?: number | null;
}

function formatLabel(format: TournamentFormat): string {
  return format === "SWISS_TOP_CUT" ? "SWISS + TOP CUT" : "SINGLE ELIM";
}

function columnHeading(column: BracketColumn): string {
  if (column.stage === "TOP_CUT") {
    if (column.cardCount === 1) return "TOP CUT — FINAL";
    if (column.cardCount === 2) return "TOP CUT — SEMIS";
    return `TOP CUT ${column.roundNumber}`;
  }
  if (column.stage === "ELIMINATION") {
    if (column.cardCount === 1) return "FINAL";
    if (column.cardCount === 2) return "SEMIFINALS";
    if (column.cardCount === 4) return "QUARTERFINALS";
    return `ROUND ${column.roundNumber}`;
  }
  return `ROUND ${column.roundNumber}`;
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return true;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function joinUrlFor(tournamentId: string, override?: string): string {
  if (override) return override;
  const origin =
    typeof window !== "undefined" && window.location.origin
      ? window.location.origin
      : "";
  return `${origin}/t/${encodeURIComponent(tournamentId)}/join`;
}

export function BracketStage({
  mode = "stage",
  tournamentId = null,
  previewSnapshot,
  controlledSnapshot,
  connectionState,
  initialBackplate,
  initialOpenMatchId = null,
  hideChrome = false,
  hideMasthead = false,
  embedded = false,
  organizer = false,
  busy = false,
  onStartRound,
  onRenameParticipant,
  onRecoverParticipant,
  onDropParticipant,
  onCounterAdd,
  onDemoWalkIn,
  onMatchSelect,
  selectedMatchId = null,
  onRunAgain,
  onExport,
  previewJoinUrl,
  previewShuffleRound = null,
}: BracketStageProps) {
  const controlled = controlledSnapshot !== undefined;
  const previewMode = controlled || previewSnapshot !== undefined;

  const [snapshot, setSnapshot] = useState<TournamentSnapshot | null>(() =>
    controlled
      ? controlledSnapshot ?? null
      : previewMode
        ? previewSnapshot ?? null
        : null,
  );
  const [conn, setConn] = useState<ConnectionState>(() =>
    previewMode ? connectionState ?? "live" : "offline",
  );
  const [backplate, setBackplate] = useState<BackplateId>(
    () => initialBackplate ?? (mode === "tv" ? "02-spiderverse-tavern" : "01-studio-paper"),
  );
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [clock, setClock] = useState(() => new Date());
  const [shuffleBanner, setShuffleBanner] = useState<string | null>(
    () => (previewShuffleRound ? `SHUFFLING & DEALING ROUND ${previewShuffleRound}…` : null),
  );
  const [fitScale, setFitScale] = useState(1);

  const standingsToggleRef = useRef<HTMLButtonElement | null>(null);
  const autoOpenedRef = useRef<Set<string>>(new Set());
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const phaseKeyRef = useRef<string | null>(null);

  /* ---- Controlled snapshot from AppWorkspace (no network). ---- */
  useEffect(() => {
    if (!controlled) return;
    setSnapshot(controlledSnapshot ?? null);
    setConn(connectionState ?? "live");
  }, [controlled, controlledSnapshot, connectionState]);

  /* AppWorkspace owns the theme switch; mirror it here. */
  useEffect(() => {
    if (initialBackplate) setBackplate(initialBackplate);
  }, [initialBackplate]);

  /* ---- Preview fixture (no network). ---- */
  useEffect(() => {
    if (!previewMode) return;
    if (!controlled) {
      setSnapshot(previewSnapshot ?? null);
      setConn(connectionState ?? "live");
    }
  }, [previewMode, controlled, previewSnapshot, connectionState]);

  /* ---- Live data: fetch + SSE. Skipped entirely in preview/controlled. ---- */
  useEffect(() => {
    if (previewMode) return;
    if (mode !== "tv" && !tournamentId) return;
    let cancelled = false;
    const applyEnvelope = (envelope: SnapshotEnvelope) => {
      if (!cancelled) setSnapshot(envelope.snapshot);
    };
    const refresh = async () => {
      try {
        applyEnvelope(mode === "tv" ? await getTvSnapshot() : await getSnapshot(tournamentId ?? ""));
      } catch {
        /* keep the last known bracket; the conn pill reports the outage */
      }
    };
    const handlers: SseHandlers = {
      onSnapshot: applyEnvelope,
      // Organizer pinned a different tournament on /tv: switch live now.
      onTvPinned: () => {
        void refresh();
      },
      onCompleted: () => {
        void refresh();
      },
      onStateChange: (state) => {
        if (!cancelled) setConn(state);
      },
    };
    const subscription =
      mode === "tv"
        ? subscribeTv(handlers)
        : subscribeTournament(tournamentId as string, handlers);
    void refresh();
    return () => {
      cancelled = true;
      subscription.close();
    };
  }, [previewMode, mode, tournamentId]);

  /* ---- TV-only mono clock chip. ---- */
  useEffect(() => {
    if (mode !== "tv" || previewMode) return;
    const timer = setInterval(() => setClock(new Date()), 1000);
    return () => clearInterval(timer);
  }, [mode, previewMode]);

  /* ---- Champion moment: splash backplate on /tv + drawer auto-open once. ---- */
  const completed = snapshot?.tournament.state === "COMPLETED";
  useEffect(() => {
    if (!snapshot || snapshot.tournament.state !== "COMPLETED") return;
    const id = snapshot.tournament.id;
    if (mode === "tv") setBackplate("03-comic-splash");
    if (!hideChrome && !autoOpenedRef.current.has(id)) {
      autoOpenedRef.current.add(id);
      setDrawerOpen(true);
    }
  }, [snapshot, mode, hideChrome]);

  /* ---- Shuffle burst: LOBBY -> IN_PROGRESS, or a new live round. ---- */
  useEffect(() => {
    if (!snapshot) return;
    const state = snapshot.tournament.state;
    const round = snapshot.tournament.current_round;
    const key = `${state}:${round}`;
    const previous = phaseKeyRef.current;
    phaseKeyRef.current = key;
    if (previous === null) return;
    if (state !== "IN_PROGRESS") return;
    const [previousState, previousRound] = previous.split(":");
    const previousNumber = Number(previousRound);
    const newRound =
      previousState === "LOBBY" ||
      (Number.isFinite(previousNumber) && round > previousNumber);
    if (!newRound) return;
    if (prefersReducedMotion()) return;
    setShuffleBanner(`SHUFFLING & DEALING ROUND ${round}…`);
    const timer = window.setTimeout(() => setShuffleBanner(null), 1400);
    return () => window.clearTimeout(timer);
  }, [snapshot]);

  const closeDrawer = useCallback(() => {
    setDrawerOpen(false);
    standingsToggleRef.current?.focus();
  }, []);

  /* ---- Backplate selector: in-memory only, [ and ] outside inputs. ---- */
  const cycleBackplate = useCallback((direction: 1 | -1) => {
    setBackplate((current) => {
      const index = BACKPLATES.indexOf(current);
      const next = (index + direction + BACKPLATES.length) % BACKPLATES.length;
      return BACKPLATES[next];
    });
  }, []);

  const handleStageKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>) => {
      const target = event.target;
      if (target instanceof HTMLElement) {
        const tag = target.tagName;
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable) {
          return;
        }
      }
      if (event.key === "]") {
        event.preventDefault();
        cycleBackplate(1);
      } else if (event.key === "[") {
        event.preventDefault();
        cycleBackplate(-1);
      }
    },
    [cycleBackplate],
  );

  /* ---- Derived bracket geometry (structural only). ---- */
  const roundCount = snapshot?.rounds.length ?? 0;
  const wideColumns = roundCount > 0 && roundCount <= 2;
  const layout = useMemo(
    () =>
      snapshot
        ? computeBracketLayout(snapshot.tournament.format, snapshot.rounds, {
            columnWidth: wideColumns ? 320 : 280,
            columnGap: wideColumns ? 64 : 40,
            matchGap: 14,
          })
        : null,
    [snapshot, wideColumns],
  );
  const names = useMemo(
    () => new Map((snapshot?.participants ?? []).map((p) => [p.id, p.display_name])),
    [snapshot],
  );
  const roundsById = useMemo(
    () => new Map((snapshot?.rounds ?? []).map((round: RoundView) => [round.id, round])),
    [snapshot],
  );
  const matchesById = useMemo(
    () => new Map((snapshot?.rounds ?? []).flatMap((round) => round.matches.map((match) => [match.id, match] as const))),
    [snapshot],
  );

  const tournament = snapshot?.tournament ?? null;
  const activeParticipants = useMemo(
    () =>
      [...(snapshot?.participants ?? [])]
        .filter((participant) => participant.status !== "DROPPED")
        .sort((a, b) => a.seed - b.seed),
    [snapshot],
  );
  const championRow =
    completed && snapshot
      ? snapshot.standings.find((row) => row.rank === 1) ?? null
      : null;
  const championName = championRow?.display_name ?? null;

  /* Champion slot: always shown for Single Elimination, and for Swiss + Top
     Cut only once a Top-Cut round exists. It is a dashed TBD from the start
     and upgrades to the gold THRONE plaque when the event completes. */
  const hasChampionSlot =
    layout !== null &&
    layout.columns.length > 0 &&
    (tournament?.format === "SINGLE_ELIMINATION" ||
      (tournament?.format === "SWISS_TOP_CUT" &&
        layout.columns.some((column) => column.stage === "TOP_CUT")));

  const columnWidth = layout?.columns[0]?.width ?? ROUND_COLUMN_WIDTH;
  const columnGap = wideColumns ? 64 : 40;
  const finalColumn = layout && layout.columns.length > 0 ? layout.columns[layout.columns.length - 1] : null;
  const finalCards =
    layout && finalColumn
      ? layout.cards.filter((card) => card.roundIndex === finalColumn.roundIndex)
      : [];
  const finalCenterY =
    finalCards.length > 0
      ? finalCards.reduce((sum, card) => sum + card.centerY, 0) / finalCards.length
      : 0;
  const canvasWidth = layout ? layout.width + (hasChampionSlot ? columnGap + columnWidth : 0) : 0;
  const canvasHeight = layout ? STAGE_HEADER_ROW + layout.height : 0;
  const championTop = layout
    ? STAGE_HEADER_ROW + Math.max(0, finalCenterY - CHAMPION_PLAQUE_HALF)
    : 0;

  /* ---- Fit-to-viewport scale for the bracket canvas (never upscales). ---- */
  useEffect(() => {
    const node = scrollerRef.current;
    if (!node || !layout || !snapshot || snapshot.tournament.state === "LOBBY") {
      setFitScale(1);
      return;
    }
    if (typeof ResizeObserver === "undefined") {
      setFitScale(1);
      return;
    }
    const compute = () => {
      const availableWidth = node.clientWidth - 32;
      const availableHeight = node.clientHeight - 32;
      if (availableWidth <= 0 || availableHeight <= 0) return;
      const raw = Math.min(1, availableWidth / Math.max(1, canvasWidth), availableHeight / Math.max(1, canvasHeight));
      const next = Math.max(0.74, Math.round(raw * 100) / 100);
      setFitScale((previous) => (Math.abs(previous - next) < 0.01 ? previous : next));
    };
    compute();
    const observer = new ResizeObserver(compute);
    observer.observe(node);
    return () => observer.disconnect();
  }, [layout, snapshot, canvasWidth, canvasHeight]);

  /* ---- Masthead: full chrome, toolbar-light, or hidden. ---- */
  const masthead = tournament && !hideMasthead ? (
    <header className="masthead masthead--minimal">
      <div className="masthead-left">
        <a className="brand-mark" href="/" aria-label="HomeBracket home">
          HOME<span>BRACKET</span>
        </a>
        <h1>{tournament.name}</h1>
        <span className="pill pill--round">
          {formatLabel(tournament.format)} · R{tournament.current_round}/{tournament.round_count}
        </span>
        {tournament.series_tag ? (
          <span className="pill pill--gold">SERIES · {tournament.series_tag}</span>
        ) : null}
      </div>
      <div className="masthead-right">
        {mode === "tv" ? <span className="pill pill--tv">TV</span> : null}
        <span
          className={
            conn === "live"
              ? "pill pill--live"
              : conn === "reconnecting"
                ? "pill pill--reconnecting"
                : "pill pill--muted"
          }
          role="status"
          data-conn-state={conn}
        >
          {CONNECTION_LABELS[conn]}
        </span>
        {mode === "tv" && !hideChrome ? (
          <span className="pill pill--round mono" role="timer">
            {clock.getHours().toString().padStart(2, "0")}:{clock.getMinutes().toString().padStart(2, "0")}
          </span>
        ) : null}
        {!hideChrome ? (
          <>
            <button
              type="button"
              ref={standingsToggleRef}
              className="btn btn-ghost standings-toggle"
              aria-expanded={drawerOpen}
              aria-haspopup="dialog"
              onClick={() => setDrawerOpen((open) => !open)}
            >
              Standings
            </button>
            <label className="sr-only" htmlFor="backplate-select">
              Backplate
            </label>
            <select
              id="backplate-select"
              className="backplate-select"
              value={backplate}
              onChange={(event) => setBackplate(event.target.value as BackplateId)}
            >
              {BACKPLATES.map((id) => (
                <option key={id} value={id}>
                  {BACKPLATE_LABELS[id]}
                </option>
              ))}
            </select>
          </>
        ) : null}
      </div>
    </header>
  ) : null;

  /* ---- Loading / empty ---- */
  const isEmpty = !snapshot || !layout;
  const isLobby = tournament?.state === "LOBBY";
  const StageLandmark = embedded ? "div" : "main";

  return (
    <section
      className="bracket-stage backplate"
      data-backplate={backplate}
      data-mode={mode}
      data-conn-state={conn}
      data-embedded={embedded ? "true" : undefined}
      data-cast={hideChrome ? "true" : undefined}
      onKeyDown={handleStageKeyDown}
    >
      <StageLandmark className="bracket-stage__main">
        {masthead}

        <div className="stage-viewport" role="region" aria-label="Bracket stage">
          {isLobby && tournament ? (
            <div className="lobby-stage">
              <div className="lobby-stage__split">
                <section className="lobby-join" aria-labelledby="lobby-join-title">
                  <div className="lobby-join__qr">
                    {previewMode ? (
                      <LocalQr seed={tournament.id} label={`Join ${tournament.name}`} />
                    ) : (
                      <img
                        src={eventJoinQrUrl(tournament.id)}
                        alt={`Join QR for ${tournament.name}`}
                        width={320}
                        height={320}
                      />
                    )}
                  </div>
                  <h2 id="lobby-join-title" className="lobby-join__headline">
                    SCAN TO JOIN
                  </h2>
                  <p className="lobby-join__url">{joinUrlFor(tournament.id, previewJoinUrl)}</p>
                  <div className="lobby-join__pills">
                    <span className="pill pill--gold">{formatLabel(tournament.format)}</span>
                    <span className="pill">
                      {tournament.round_count} ROUND{tournament.round_count === 1 ? "" : "S"}
                    </span>
                    {tournament.top_cut_size ? (
                      <span className="pill">TOP {tournament.top_cut_size}</span>
                    ) : null}
                  </div>
                  {organizer && onStartRound ? (
                    <div className="lobby-join__cta">
                      <button
                        type="button"
                        className="btn btn-primary lobby-start"
                        onClick={onStartRound}
                        disabled={busy || activeParticipants.length < 2}
                      >
                        SHUFFLE &amp; START ROUND 1
                      </button>
                      {activeParticipants.length < 2 ? (
                        <p className="field-hint" role="status">
                          Need 2+ players
                        </p>
                      ) : null}
                    </div>
                  ) : (
                    <p className="lobby-join__hint">Waiting for the organizer to shuffle Round 1…</p>
                  )}
                </section>

                <section className="lobby-roster" aria-labelledby="lobby-roster-title">
                  <header className="lobby-roster__head">
                    <div>
                      <h2 id="lobby-roster-title">
                        PLAYERS · {activeParticipants.length}
                      </h2>
                    </div>
                    {(organizer && onCounterAdd) || onDemoWalkIn ? (
                      <div className="lobby-roster__actions">
                        {onDemoWalkIn ? (
                          <button
                            type="button"
                            className="btn btn-demo"
                            onClick={onDemoWalkIn}
                          >
                            + Simulate Walk-In
                          </button>
                        ) : null}
                        {organizer && onCounterAdd ? (
                          <button type="button" className="btn" onClick={onCounterAdd}>
                            + Counter Add
                          </button>
                        ) : null}
                      </div>
                    ) : null}
                  </header>
                  {activeParticipants.length === 0 ? (
                    <p className="lobby-roster__empty">
                      Waiting for players to scan the QR.
                    </p>
                  ) : (
                    <div className="lobby-roster__grid" role="list" aria-label="Checked-in players">
                      {activeParticipants.map((participant, index) => (
                        <article
                          key={participant.id}
                          className="lobby-player"
                          role="listitem"
                          style={{ animationDelay: `${Math.min(index, 12) * 55}ms` }}
                        >
                          <span className="lobby-player__seat mono" aria-label={`Check-in ${index + 1}`}>
                            {String(index + 1).padStart(2, "0")}
                          </span>
                          <span className="lobby-player__name display-name">
                            {participant.display_name}
                          </span>
                          <span className="pill pill--gold lobby-player__status">IN</span>
                          {organizer ? (
                            <div className="lobby-player__actions">
                              {onRenameParticipant ? (
                                <button
                                  type="button"
                                  className="btn"
                                  onClick={() => onRenameParticipant(participant)}
                                >
                                  Rename
                                </button>
                              ) : null}
                              {onRecoverParticipant ? (
                                <button
                                  type="button"
                                  className="btn"
                                  onClick={() => onRecoverParticipant(participant)}
                                >
                                  Recovery QR
                                </button>
                              ) : null}
                              {onDropParticipant ? (
                                <button
                                  type="button"
                                  className="btn btn-danger"
                                  onClick={() => onDropParticipant(participant)}
                                >
                                  Drop
                                </button>
                              ) : null}
                            </div>
                          ) : null}
                        </article>
                      ))}
                    </div>
                  )}
                </section>
              </div>
            </div>
          ) : isEmpty ? (
            <div className={mode === "tv" ? "empty-state" : "loading-state"} role="status">
              <p>
                {mode === "tv"
                  ? "WAITING FOR THE ORGANIZER TO PIN AN EVENT"
                  : "LOADING BRACKET…"}
              </p>
            </div>
          ) : (
            <>
              {completed ? (
                <div className="champion-banner" role="status" aria-label="Champion">
                  <span className="champion-banner__crown" aria-hidden="true">♛</span>
                  <div className="champion-banner__copy">
                    <span className="eyebrow">TOURNAMENT CHAMPION</span>
                    <h2 className="champion-banner__name">
                      {championName ?? "CHAMPION"}
                    </h2>
                    {championRow ? (
                      <span className="champion-banner__record mono">
                        {championRow.wins}W · {championRow.losses}L
                        {championRow.byes > 0 ? ` · ${championRow.byes}B` : ""} · {championRow.match_points} PTS
                      </span>
                    ) : null}
                  </div>
                  {organizer ? (
                    <div className="champion-banner__actions">
                      {onRunAgain ? (
                        <button type="button" className="btn" onClick={onRunAgain}>
                          Run Again
                        </button>
                      ) : null}
                      {onExport ? (
                        <button type="button" className="btn" onClick={onExport}>
                          Export CSV
                        </button>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ) : null}

              <div className="stage-scroll" role="region" aria-label="Bracket board" ref={scrollerRef}>
                <div
                  className="stage-fit"
                  style={{
                    width: canvasWidth * fitScale,
                    height: canvasHeight * fitScale,
                  }}
                >
                  <div
                    className="bracket-canvas"
                    data-layout-rev={layout.layoutRev}
                    style={{
                      width: canvasWidth,
                      height: canvasHeight,
                      transform: `scale(${fitScale})`,
                      transformOrigin: "top left",
                    }}
                  >
                    {layout!.columns.map((column) => {
                      const round = column.roundId ? roundsById.get(column.roundId) : undefined;
                      const tableau = CARD_TABLEAUS[column.roundIndex % CARD_TABLEAUS.length];
                      return (
                        <div
                          key={column.roundIndex}
                          className={`round-header round-header--${tableau}`}
                          data-stage={column.stage}
                          data-tableau={tableau}
                          style={{
                            position: "absolute",
                            left: column.x,
                            top: 0,
                            width: column.width,
                          }}
                        >
                          <span className="round-header__title">{columnHeading(column)}</span>
                          <span className="round-header__meta">
                            <small>
                              {column.cardCount} MATCHES
                              {round?.status === "COMPLETED" ? " · DONE" : round?.status === "ACTIVE" ? " · LIVE" : ""}
                            </small>
                            {round?.status === "COMPLETED" ? (
                              <span className="check-chip" role="img" aria-label="Round complete">
                                ✓
                              </span>
                            ) : null}
                          </span>
                        </div>
                      );
                    })}

                    <div
                      className="bracket-card-layer"
                      style={{
                        position: "absolute",
                        left: 0,
                        top: STAGE_HEADER_ROW,
                        width: layout!.width,
                        height: layout!.height,
                      }}
                    >
                      <svg
                        className="bracket-connectors"
                        viewBox={`0 0 ${layout!.width} ${layout!.height}`}
                        aria-hidden="true"
                        focusable="false"
                      >
                        {layout!.elbows.map((elbow) => (
                          <path
                            key={`elbow:${elbow.fromMatchId}:${elbow.toMatchId}`}
                            d={elbow.path}
                            stroke="var(--connector-stroke)"
                            strokeWidth={3}
                          />
                        ))}
                        {layout!.seedLanes.map((lane) => (
                          <path
                            key={`lane:${lane.order}`}
                            d={lane.path}
                            stroke="var(--connector-stroke)"
                            strokeWidth={3}
                          />
                        ))}
                      </svg>

                      {layout!.seedLanes.map((lane) => (
                        <span
                          key={`chip:${lane.order}`}
                          className="seed-chip"
                          data-seed={lane.seed}
                          style={{ position: "absolute", left: lane.x, top: lane.y }}
                        >
                          {lane.label}
                        </span>
                      ))}

                      {layout!.cards.map((box) => {
                        const match = matchesById.get(box.matchId);
                        if (!match) return null;
                        const column = layout!.columns[box.roundIndex];
                        return (
                          <MatchCard
                            key={box.matchId}
                            match={match}
                            box={box}
                            tier={box.tier}
                            names={names}
                            columnLabel={column ? columnHeading(column) : undefined}
                            initialOpen={initialOpenMatchId === box.matchId}
                            onSelect={onMatchSelect}
                            selected={selectedMatchId === box.matchId}
                          />
                        );
                      })}
                    </div>

                    {hasChampionSlot ? (
                      completed && championName ? (
                        <section
                          className="champion-plaque champion-plaque--throne"
                          role="status"
                          aria-label="Champion"
                          style={{
                            position: "absolute",
                            left: layout!.width + columnGap,
                            top: championTop,
                            width: columnWidth,
                          }}
                        >
                          <span className="champion-plaque__crown" aria-hidden="true">♛</span>
                          <span className="eyebrow">TOURNAMENT CHAMPION</span>
                          <h2>THRONE!</h2>
                          <p className="champion-name">{championName}</p>
                        </section>
                      ) : (
                        <section
                          className="champion-plaque champion-plaque--tbd"
                          aria-label="Champion"
                          style={{
                            position: "absolute",
                            left: layout!.width + columnGap,
                            top: championTop,
                            width: columnWidth,
                          }}
                        >
                          <span className="eyebrow">TOURNAMENT CHAMPION</span>
                          <h2 aria-hidden="true">?</h2>
                          <p className="champion-name">TBD CHAMPION</p>
                        </section>
                      )
                    ) : null}
                  </div>
                </div>
              </div>
            </>
          )}

          {shuffleBanner ? (
            <div className="shuffle-burst" role="status" aria-live="polite">
              <span className="shuffle-burst__card">{shuffleBanner}</span>
            </div>
          ) : null}

          {completed && !isLobby ? (
            <div className="burst" aria-hidden="true">THRONE!</div>
          ) : null}
        </div>

        {!hideChrome ? (
          <StandingsDrawer
            rows={snapshot?.standings ?? []}
            open={drawerOpen}
            onClose={closeDrawer}
            completed={completed}
          />
        ) : null}
      </StageLandmark>
    </section>
  );
}

export default BracketStage;
