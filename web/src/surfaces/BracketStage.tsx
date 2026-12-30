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
  RoundStage,
  RoundView,
  SnapshotEnvelope,
  StandingRow,
  TournamentFormat,
  TournamentSnapshot,
} from "../contracts";
import { CARD_TABLEAUS, MatchCard, type CardTableau } from "../components/MatchCard";
import { LocalQr } from "../components/LocalQr";
import { StandingsDrawer } from "../components/StandingsDrawer";
import {
  ARENA_COLUMN_GAP,
  ARENA_COLUMN_WIDTH,
  ARENA_MATCH_GAP,
  MATCH_CARD_HEIGHTS,
  MATCH_HEADER_HEIGHTS,
  MATCH_SEAT_HEIGHTS,
  ROUND_COLUMN_WIDTH,
  bracketSeedOrder,
  computeArenaBracketLayout,
  computeBracketLayout,
  selectMatchTier,
  type ArenaBracketColumn,
  type ArenaBracketLayout,
  type BracketCardBox,
  type BracketColumn,
  type BracketMatchStructure,
  type BracketRoundStructure,
  type MatchTier,
} from "../layout/bracketLayout";

/**
 * Surface 1 — the living bracket stage.
 *
 * /t/:id/display (org-free cast view), Present Mode, and the embedded stage
 * inside AppWorkspace all share this surface. It is display-only for players;
 * when the organizer is unlocked AppWorkspace injects callbacks so the stage
 * becomes the place where every state change happens:
 *   LOBBY        -> full-bleed split Check-In stage (giant Join QR + live roster)
 *   IN_PROGRESS  -> shuffle burst + full pre-drawn NCAA/DBZ Arena bracket + right Match Inspector
 *   COMPLETED    -> champion banner above the final bracket
 */

export const BACKPLATES = [
  "01-studio-paper",
  "02-spiderverse-tavern",
  "03-comic-splash",
] as const;
export type BackplateId = (typeof BACKPLATES)[number];

export type BracketLayoutMode = "arena" | "classic";

const BACKPLATE_LABELS: Record<BackplateId, string> = {
  "01-studio-paper": "01 · Studio Paper",
  "02-spiderverse-tavern": "02 · Spiderverse Tavern",
  "03-comic-splash": "03 · Comic Splash",
};

/** Classic round-column header row height (52px header plate + 16px breathing gap). */
const STAGE_HEADER_ROW = 68;
/** Arena two-tier header height (32px Block A / Grand Final / Block B banner + 52px round header + gap). */
const ARENA_BLOCK_ROW_TOP = 0;
const ARENA_ROUND_HEADER_TOP = 38;
const ARENA_HEADER_ROW = 104;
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
  /** Overrides the default layout mode ("arena" symmetrical tree by default). */
  initialLayoutMode?: BracketLayoutMode;
  /** Storybook / test fixture: render this match's detail popover open. */
  initialOpenMatchId?: string | null;
  /** Strip organizer controls (Standings/backplate/layout toggle/clock) for cast views. */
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

interface ProjectedSeatSpec {
  slot: 0 | 1;
  seed: number | null;
  label: string;
  isProjectedLeader: boolean;
  isAdvancingWinner?: boolean;
}

interface ProjectedMatchSpec {
  id: string;
  roundNumber: number;
  stage: RoundStage;
  matchIndex: number;
  headerLeft: string;
  badgeLabel: string;
  seats: [ProjectedSeatSpec, ProjectedSeatSpec];
  stripLabel: string;
  tableau: CardTableau;
  isUpcomingSwiss?: boolean;
}

interface UpcomingSwissColumnSpec {
  roundNumber: number;
  x: number;
  width: number;
  tier: MatchTier;
  cardHeight: number;
  matchGap: number;
  matches: ProjectedMatchSpec[];
}

function formatLabel(format: TournamentFormat, topCutSize: number | null): string {
  if (format === "SINGLE_ELIMINATION") return "SINGLE ELIM";
  if (topCutSize !== null && topCutSize >= 2) return "SWISS + TOP CUT";
  return "SWISS";
}

function columnHeading(column: BracketColumn): string {
  if (column.stage === "TOP_CUT") {
    if (column.cardCount === 1) return "TOP CUT — FINAL";
    if (column.cardCount === 2) return "TOP CUT — SEMIS";
    if (column.cardCount === 4) return "TOP CUT — QUARTERS";
    return `TOP CUT ${column.roundNumber}`;
  }
  if (column.stage === "ELIMINATION") {
    if (column.cardCount === 1) return "FINAL";
    if (column.cardCount === 2) return "SEMIFINALS";
    if (column.cardCount === 4) return "QUARTERFINALS";
    if (column.cardCount === 8) return "ROUND OF 16";
    return `ROUND ${column.roundNumber}`;
  }
  return `ROUND ${column.roundNumber}`;
}

function arenaColumnHeading(column: ArenaBracketColumn): string {
  if (column.stage === "TOP_CUT") {
    if (column.roundCardCount === 1) return "TOP CUT — FINAL";
    if (column.roundCardCount === 2) return "TOP CUT — SEMIS";
    if (column.roundCardCount === 4) return "TOP CUT — QUARTERS";
    return `TOP CUT ${column.roundNumber}`;
  }
  if (column.stage === "ELIMINATION") {
    if (column.roundCardCount === 1) return "GRAND FINAL";
    if (column.roundCardCount === 2) return "SEMIFINALS";
    if (column.roundCardCount === 4) return "QUARTERFINALS";
    if (column.roundCardCount === 8) return "ROUND OF 16";
    return `ROUND ${column.roundNumber}`;
  }
  return `ROUND ${column.roundNumber}`;
}

function normalizePowerOfTwoField(rawSize: number): number {
  const clamped = Math.max(2, rawSize);
  const power = 2 ** Math.ceil(Math.log2(clamped));
  return Math.min(32, Math.max(2, power));
}

function isAdvancingMatch(match: MatchView | undefined): boolean {
  if (!match) return false;
  if (match.status === "CONFIRMED") return true;
  if (match.resolved_by === "ADMIN_OVERRIDE") return true;
  if (match.status === "BYE" && match.winner_id !== null) return true;
  return false;
}

function feederWinnerLabel(prevMatchCount: number, feederIndex: number): string {
  if (prevMatchCount === 2) {
    return feederIndex === 0 ? "BLOCK A WINNER" : "BLOCK B WINNER";
  }
  if (prevMatchCount === 4) {
    return `WINNER QF ${feederIndex + 1}`;
  }
  if (prevMatchCount === 8) {
    return `WINNER R16 ${feederIndex + 1}`;
  }
  return `WINNER M${feederIndex + 1}`;
}

function elimProjectedCardHeader(matchCount: number, matchIndex: number, stage: RoundStage): string {
  const blockPrefix = matchIndex < Math.ceil(matchCount / 2) ? "BLOCK A" : "BLOCK B";
  if (stage === "TOP_CUT") {
    if (matchCount === 1) return "TOP CUT — FINAL";
    if (matchCount === 2) return `${blockPrefix} · SEMI ${matchIndex + 1}`;
    if (matchCount === 4) return `${blockPrefix} · QF ${matchIndex + 1}`;
    return `TOP CUT · M${matchIndex + 1}`;
  }
  if (matchCount === 1) return "GRAND FINAL";
  if (matchCount === 2) return `${blockPrefix} · SEMI ${matchIndex + 1}`;
  if (matchCount === 4) return `${blockPrefix} · QF ${matchIndex + 1}`;
  return `${blockPrefix} · M${matchIndex + 1}`;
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

/**
 * Projected / upcoming slot card. Uses article.match-card-projected (never
 * .match-card or .match-card__strip) so real backend match counts in unit and
 * E2E tests stay 100% preserved while pre-drawing the entire tournament upfront.
 */
function ProjectedMatchCard({
  spec,
  x,
  y,
  width,
  tier,
}: {
  spec: ProjectedMatchSpec;
  x: number;
  y: number;
  width: number;
  tier: MatchTier;
}) {
  const height = MATCH_CARD_HEIGHTS[tier];
  const showVs = !spec.isUpcomingSwiss;
  return (
    <article
      className={
        "match-card-projected" +
        " match-card-projected--" +
        tier +
        (spec.isUpcomingSwiss ? " match-card-projected--swiss" : "")
      }
      data-projected="true"
      data-tier={tier}
      data-tableau={spec.tableau}
      data-projected-id={spec.id}
      style={{
        position: "absolute",
        left: x,
        top: y,
        width,
        height,
      }}
    >
      <header className="match-card-projected__header">
        <span>{spec.headerLeft}</span>
        <span className="proj-pill">{spec.badgeLabel}</span>
      </header>

      <div className="match-card-projected__seats">
        {spec.seats.map((seat) => (
          <div
            key={seat.slot}
            className={
              "match-card-projected__seat" +
              (seat.isAdvancingWinner ? " is-advancing" : "")
            }
          >
            <span className="match-card-projected__fighter">
              {seat.seed !== null ? (
                <span className="seat-seed-badge" data-seed={seat.seed}>
                  #{seat.seed}
                </span>
              ) : null}
              <span
                className={
                  "match-card-projected__name" +
                  (seat.isProjectedLeader || seat.isAdvancingWinner ? " seat-name" : "")
                }
              >
                {seat.label}
              </span>
            </span>
            {seat.isProjectedLeader ? (
              <span className="proj-pill proj-pill--seat">PROJ</span>
            ) : seat.isAdvancingWinner ? (
              <span className="proj-pill proj-pill--adv">ADV</span>
            ) : null}
          </div>
        ))}
        {showVs ? (
          <span
            className="arena-vs-badge arena-vs-badge--inline"
            data-tier={tier}
            aria-hidden="true"
          >
            VS
          </span>
        ) : null}
      </div>

      <footer className="match-card-projected__strip">
        <span className="match-card-projected__strip-label">{spec.stripLabel}</span>
      </footer>
    </article>
  );
}

/**
 * Synthesize any missing future rounds of an elimination or Top-Cut tree so the
 * bracket ALWAYS draws all the way to the 1-match Grand Final upfront.
 */
function ensureCompleteTreeRounds(params: {
  existingRounds: readonly RoundView[];
  stage: "ELIMINATION" | "TOP_CUT";
  targetFieldSize: number;
  startRoundNumber: number;
  standings: readonly StandingRow[];
  activeParticipants: readonly ParticipantView[];
  names: ReadonlyMap<string, string>;
  seedByParticipantId: ReadonlyMap<string, number>;
  matchesById: ReadonlyMap<string, MatchView>;
}): {
  rounds: BracketRoundStructure[];
  projectedById: Map<string, ProjectedMatchSpec>;
} {
  const {
    existingRounds,
    stage,
    targetFieldSize,
    startRoundNumber,
    standings,
    activeParticipants,
    names,
    seedByParticipantId,
    matchesById,
  } = params;

  const projectedById = new Map<string, ProjectedMatchSpec>();
  const sortedExisting = [...existingRounds].sort((a, b) => a.number - b.number);

  const activeStandings = [...standings]
    .filter((row) => row.status !== "DROPPED")
    .sort((a, b) => a.rank - b.rank);

  const resolveProjectedSeedSeat = (slot: 0 | 1, seed: number): ProjectedSeatSpec => {
    if (stage === "TOP_CUT") {
      if (activeStandings.length > 0) {
        const leader =
          activeStandings.find((row) => row.rank === seed) ?? activeStandings[seed - 1];
        if (leader) {
          return {
            slot,
            seed,
            label: leader.display_name,
            isProjectedLeader: true,
          };
        }
      }
      return {
        slot,
        seed,
        label: "SEED",
        isProjectedLeader: false,
      };
    }

    const seededPlayer =
      activeParticipants.find((p) => p.seed === seed) ?? activeParticipants[seed - 1];
    if (seededPlayer) {
      return {
        slot,
        seed,
        label: seededPlayer.display_name,
        isProjectedLeader: true,
      };
    }
    return {
      slot,
      seed,
      label: "SEED",
      isProjectedLeader: false,
    };
  };

  if (sortedExisting.length === 0) {
    const field = normalizePowerOfTwoField(targetFieldSize);
    const totalRounds = Math.max(1, Math.round(Math.log2(field)));
    const seedOrder = bracketSeedOrder(field);
    const prefix = stage === "TOP_CUT" ? "proj-tc" : "proj-elim";
    const builtRounds: Array<{
      id: string;
      number: number;
      stage: RoundStage;
      matches: BracketMatchStructure[];
    }> = [];

    for (let r = 0; r < totalRounds; r += 1) {
      const matchCount = field / 2 ** (r + 1);
      const roundNumber = startRoundNumber + r;
      const roundId = `${prefix}-r${roundNumber}`;
      const nextRoundNumber = roundNumber + 1;
      const matches: BracketMatchStructure[] = [];

      for (let m = 0; m < matchCount; m += 1) {
        const id = `${prefix}-r${roundNumber}-m${m}`;
        const nextMatchId =
          r < totalRounds - 1
            ? `${prefix}-r${nextRoundNumber}-m${Math.floor(m / 2)}`
            : null;
        const nextSlot = r < totalRounds - 1 ? ((m % 2) as 0 | 1) : null;
        matches.push({
          id,
          match_index: m,
          next_match_id: nextMatchId,
          next_slot: nextSlot,
        });

        const seats: [ProjectedSeatSpec, ProjectedSeatSpec] =
          r === 0
            ? [
                resolveProjectedSeedSeat(0, seedOrder[m * 2] ?? m * 2 + 1),
                resolveProjectedSeedSeat(1, seedOrder[m * 2 + 1] ?? m * 2 + 2),
              ]
            : [
                {
                  slot: 0,
                  seed: null,
                  label: feederWinnerLabel(matchCount * 2, m * 2),
                  isProjectedLeader: false,
                },
                {
                  slot: 1,
                  seed: null,
                  label: feederWinnerLabel(matchCount * 2, m * 2 + 1),
                  isProjectedLeader: false,
                },
              ];

        projectedById.set(id, {
          id,
          roundNumber,
          stage,
          matchIndex: m,
          headerLeft: elimProjectedCardHeader(matchCount, m, stage),
          badgeLabel: "PROJECTED",
          seats,
          stripLabel:
            matchCount === 1
              ? stage === "TOP_CUT"
                ? `TOP ${field} FINAL — PROJECTED`
                : "GRAND FINAL — PROJECTED"
              : stage === "TOP_CUT"
                ? `PROJECTED TOP ${field} CUT`
                : "PROJECTED BRACKET SLOT",
          tableau: matchCount === 1 ? "gold" : CARD_TABLEAUS[m % CARD_TABLEAUS.length],
        });
      }

      builtRounds.push({
        id: roundId,
        number: roundNumber,
        stage,
        matches,
      });
    }

    return { rounds: builtRounds, projectedById };
  }

  // Start with existing rounds; if the final round still has >1 match, append
  // projected rounds until reaching the 1-match Grand Final.
  const built: Array<{
    id: string;
    number: number;
    stage: RoundStage;
    matches: BracketMatchStructure[];
  }> = sortedExisting.map((r) => ({
    id: r.id,
    number: r.number,
    stage: r.stage,
    matches: [...r.matches]
      .sort((a, b) => a.match_index - b.match_index)
      .map((m) => ({
        id: m.id,
        match_index: m.match_index,
        next_match_id: m.next_match_id,
        next_slot: m.next_slot,
      })),
  }));

  const prefix = stage === "TOP_CUT" ? "proj-tc" : "proj-elim";
  let lastRound = built[built.length - 1]!;
  while (lastRound.matches.length > 1) {
    const prevCount = lastRound.matches.length;
    const nextCount = Math.ceil(prevCount / 2);
    const nextRoundNumber = lastRound.number + 1;
    const nextRoundId = `${prefix}-r${nextRoundNumber}`;
    const nextMatches: BracketMatchStructure[] = [];

    // Ensure previous round links forward cleanly into the newly synthesized round.
    lastRound.matches = lastRound.matches.map((prevMatch, idx) => ({
      ...prevMatch,
      next_match_id:
        prevMatch.next_match_id ?? `${prefix}-r${nextRoundNumber}-m${Math.floor(idx / 2)}`,
      next_slot: prevMatch.next_slot ?? ((idx % 2) as 0 | 1),
    }));

    for (let m = 0; m < nextCount; m += 1) {
      const id = `${prefix}-r${nextRoundNumber}-m${m}`;
      const futureNextId =
        nextCount > 1
          ? `${prefix}-r${nextRoundNumber + 1}-m${Math.floor(m / 2)}`
          : null;
      const futureNextSlot = nextCount > 1 ? ((m % 2) as 0 | 1) : null;
      nextMatches.push({
        id,
        match_index: m,
        next_match_id: futureNextId,
        next_slot: futureNextSlot,
      });

      const resolveFeederSeat = (slot: 0 | 1, feederIdx: number): ProjectedSeatSpec => {
        const feederStruct = lastRound.matches[feederIdx];
        const realFeeder = feederStruct ? matchesById.get(feederStruct.id) : undefined;
        if (realFeeder && isAdvancingMatch(realFeeder) && realFeeder.winner_id) {
          return {
            slot,
            seed: seedByParticipantId.get(realFeeder.winner_id) ?? null,
            label: names.get(realFeeder.winner_id) ?? "TBD",
            isProjectedLeader: false,
            isAdvancingWinner: true,
          };
        }
        return {
          slot,
          seed: null,
          label: feederWinnerLabel(prevCount, feederIdx),
          isProjectedLeader: false,
        };
      };

      projectedById.set(id, {
        id,
        roundNumber: nextRoundNumber,
        stage,
        matchIndex: m,
        headerLeft: elimProjectedCardHeader(nextCount, m, stage),
        badgeLabel: "PROJECTED",
        seats: [resolveFeederSeat(0, m * 2), resolveFeederSeat(1, m * 2 + 1)],
        stripLabel:
          nextCount === 1 ? "GRAND FINAL — PROJECTED" : "PROJECTED BRACKET SLOT",
        tableau: nextCount === 1 ? "gold" : CARD_TABLEAUS[m % CARD_TABLEAUS.length],
      });
    }

    const appended = {
      id: nextRoundId,
      number: nextRoundNumber,
      stage,
      matches: nextMatches,
    };
    built.push(appended);
    lastRound = appended;
  }

  return { rounds: built, projectedById };
}

export function BracketStage({
  mode = "stage",
  tournamentId = null,
  previewSnapshot,
  controlledSnapshot,
  connectionState,
  initialBackplate,
  initialLayoutMode = "arena",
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
  const [layoutMode, setLayoutMode] = useState<BracketLayoutMode>(initialLayoutMode);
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

  /* ---- Participant & match lookup maps ---- */
  const tournament = snapshot?.tournament ?? null;
  const activeParticipants = useMemo(
    () =>
      [...(snapshot?.participants ?? [])]
        .filter((participant) => participant.status !== "DROPPED")
        .sort((a, b) => a.seed - b.seed),
    [snapshot],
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
    () =>
      new Map(
        (snapshot?.rounds ?? []).flatMap((round) =>
          round.matches.map((match) => [match.id, match] as const),
        ),
      ),
    [snapshot],
  );

  /* Seed badge lookup: Top-Cut seeding order for TOP_CUT, participant seed for ELIMINATION. */
  const seedByParticipantId = useMemo(() => {
    const map = new Map<string, number>();
    for (const p of snapshot?.participants ?? []) {
      map.set(p.id, p.seed);
    }
    if (snapshot?.tournament.format === "SWISS_TOP_CUT") {
      const topCutRounds = snapshot.rounds
        .filter((r) => r.stage === "TOP_CUT")
        .sort((a, b) => a.number - b.number);
      const openingTopCut = topCutRounds[0];
      if (openingTopCut) {
        const sortedMatches = [...openingTopCut.matches].sort(
          (a, b) => a.match_index - b.match_index,
        );
        const order = bracketSeedOrder(sortedMatches.length * 2);
        sortedMatches.forEach((m, mIdx) => {
          for (const seat of m.seats) {
            const topCutSeed = order[mIdx * 2 + seat.slot];
            if (topCutSeed !== undefined) {
              map.set(seat.participant_id, topCutSeed);
            }
          }
        });
      } else {
        for (const row of snapshot.standings) {
          if (row.status !== "DROPPED") {
            map.set(row.participant_id, row.rank);
          }
        }
      }
    }
    return map;
  }, [snapshot]);

  /* ---- Full Pre-Drawn Tournament Models (Zero 'Slowly Unveiling') ---- */
  const stageModel = useMemo(() => {
    if (!snapshot || !tournament) return null;

    const isSingleElim = tournament.format === "SINGLE_ELIMINATION";
    const hasTopCut =
      tournament.format === "SWISS_TOP_CUT" &&
      tournament.top_cut_size !== null &&
      tournament.top_cut_size >= 2;
    const isPureSwiss = tournament.format === "SWISS_TOP_CUT" && !hasTopCut;

    const swissRounds = [...snapshot.rounds]
      .filter((r) => r.stage === "SWISS")
      .sort((a, b) => a.number - b.number);
    const realTopCutRounds = [...snapshot.rounds]
      .filter((r) => r.stage === "TOP_CUT")
      .sort((a, b) => a.number - b.number);
    const realElimRounds = [...snapshot.rounds]
      .filter((r) => r.stage === "ELIMINATION")
      .sort((a, b) => a.number - b.number);

    const topCutStarted = realTopCutRounds.length > 0;
    const inSwissPhase =
      !isSingleElim && !topCutStarted && tournament.state !== "COMPLETED";

    // Synthesize upcoming Swiss round numbers when Swiss is still underway.
    const totalSwissScheduled = isSingleElim
      ? 0
      : Math.max(swissRounds.length, tournament.round_count || 0);
    const existingSwissNums = new Set(swissRounds.map((r) => r.number));
    const upcomingSwissNums: number[] = [];
    if (inSwissPhase) {
      for (let n = 1; n <= totalSwissScheduled; n += 1) {
        if (!existingSwissNums.has(n)) {
          upcomingSwissNums.push(n);
        }
      }
    }
    const expectedSwissPairings =
      swissRounds.length > 0
        ? Math.max(1, swissRounds[swissRounds.length - 1]!.matches.length)
        : Math.max(1, Math.ceil(Math.max(2, activeParticipants.length) / 2));

    // Synthesize complete elimination or Top-Cut tree rounds upfront.
    let treeData: {
      rounds: BracketRoundStructure[];
      projectedById: Map<string, ProjectedMatchSpec>;
      includeSeedLanes: boolean;
      isProjectedTree: boolean;
    } | null = null;

    if (isSingleElim) {
      const built = ensureCompleteTreeRounds({
        existingRounds: realElimRounds,
        stage: "ELIMINATION",
        targetFieldSize: Math.max(2, activeParticipants.length),
        startRoundNumber: 1,
        standings: snapshot.standings,
        activeParticipants,
        names,
        seedByParticipantId,
        matchesById,
      });
      treeData = {
        rounds: built.rounds,
        projectedById: built.projectedById,
        includeSeedLanes: built.rounds.length === 1,
        isProjectedTree: realElimRounds.length === 0,
      };
    } else if (hasTopCut) {
      const cutField = normalizePowerOfTwoField(tournament.top_cut_size ?? 4);
      const startNum = Math.max(totalSwissScheduled, swissRounds.length) + 1;
      const built = ensureCompleteTreeRounds({
        existingRounds: realTopCutRounds,
        stage: "TOP_CUT",
        targetFieldSize: cutField,
        startRoundNumber: startNum,
        standings: snapshot.standings,
        activeParticipants,
        names,
        seedByParticipantId,
        matchesById,
      });
      treeData = {
        rounds: built.rounds,
        projectedById: built.projectedById,
        includeSeedLanes: true,
        isProjectedTree: !topCutStarted,
      };
    }

    // Arena tree layout (for SINGLE_ELIMINATION and SWISS_TOP_CUT's Top-Cut tree).
    const arenaLayout: ArenaBracketLayout | null = treeData
      ? computeArenaBracketLayout(treeData.rounds, {
          columnWidth: ARENA_COLUMN_WIDTH,
          columnGap: ARENA_COLUMN_GAP,
          matchGap: ARENA_MATCH_GAP,
          includeSeedLanes: treeData.includeSeedLanes,
        })
      : null;

    // Swiss Qualifier layout (started Swiss rounds + upcoming dashed Swiss columns).
    const totalSwissCols = swissRounds.length + upcomingSwissNums.length;
    const swissColWidth = totalSwissCols <= 2 ? 280 : 244;
    const swissColGap = totalSwissCols <= 2 ? 36 : 24;
    const swissMatchGap = 14;
    const swissBaseLayout =
      !isSingleElim && swissRounds.length > 0
        ? computeBracketLayout("SWISS_TOP_CUT", swissRounds, {
            columnWidth: swissColWidth,
            columnGap: swissColGap,
            matchGap: swissMatchGap,
          })
        : null;

    const upcomingTier = selectMatchTier(expectedSwissPairings);
    const upcomingCardHeight = MATCH_CARD_HEIGHTS[upcomingTier];
    const upcomingSwissCols: UpcomingSwissColumnSpec[] = upcomingSwissNums.map(
      (roundNum, idx) => {
        const baseRight = swissBaseLayout ? swissBaseLayout.width : 0;
        const startX =
          baseRight > 0 ? baseRight + swissColGap : 0;
        const x = startX + idx * (swissColWidth + swissColGap);
        const matches: ProjectedMatchSpec[] = Array.from(
          { length: expectedSwissPairings },
          (_, mIdx) => {
            const id = `proj-swiss-r${roundNum}-m${mIdx}`;
            return {
              id,
              roundNumber: roundNum,
              stage: "SWISS",
              matchIndex: mIdx,
              headerLeft: `TABLE ${mIdx + 1}`,
              badgeLabel: "UPCOMING",
              seats: [
                {
                  slot: 0,
                  seed: null,
                  label: `R${roundNum} SWISS SEAT A`,
                  isProjectedLeader: false,
                },
                {
                  slot: 1,
                  seed: null,
                  label: `R${roundNum} SWISS SEAT B`,
                  isProjectedLeader: false,
                },
              ],
              stripLabel: `ROUND ${roundNum} — UPCOMING`,
              tableau: CARD_TABLEAUS[mIdx % CARD_TABLEAUS.length],
              isUpcomingSwiss: true,
            };
          },
        );
        return {
          roundNumber: roundNum,
          x,
          width: swissColWidth,
          tier: upcomingTier,
          cardHeight: upcomingCardHeight,
          matchGap: swissMatchGap,
          matches,
        };
      },
    );

    const upcomingSwissHeight =
      upcomingSwissCols.length > 0
        ? expectedSwissPairings * upcomingCardHeight +
          Math.max(0, expectedSwissPairings - 1) * swissMatchGap
        : 0;
    const swissZoneWidth =
      upcomingSwissCols.length > 0
        ? upcomingSwissCols[upcomingSwissCols.length - 1]!.x + swissColWidth
        : swissBaseLayout?.width ?? 0;
    const swissZoneBodyHeight = Math.max(
      swissBaseLayout?.height ?? 0,
      upcomingSwissHeight,
    );

    // Classic linear layout (used when layoutMode === "classic").
    const classicProjectedById = new Map<string, ProjectedMatchSpec>(
      treeData?.projectedById ?? [],
    );
    const upcomingAsRoundStructs: BracketRoundStructure[] = upcomingSwissCols.map(
      (col) => {
        for (const m of col.matches) {
          classicProjectedById.set(m.id, m);
        }
        return {
          id: `proj-swiss-col-${col.roundNumber}`,
          number: col.roundNumber,
          stage: "SWISS" as const,
          matches: col.matches.map((m) => ({
            id: m.id,
            match_index: m.matchIndex,
          })),
        };
      },
    );

    const classicRounds: BracketRoundStructure[] = isSingleElim
      ? treeData?.rounds ?? []
      : [
          ...swissRounds,
          ...upcomingAsRoundStructs,
          ...(treeData?.rounds ?? []),
        ];
    const classicWide = classicRounds.length > 0 && classicRounds.length <= 2;
    const classicColGap = classicWide ? 56 : 32;
    const classicColWidth = classicWide ? 300 : 244;
    const classicLayout = computeBracketLayout(
      tournament.format,
      classicRounds,
      {
        columnWidth: classicColWidth,
        columnGap: classicColGap,
        matchGap: 14,
      },
    );

    return {
      isSingleElim,
      hasTopCut,
      isPureSwiss,
      topCutStarted,
      inSwissPhase,
      swissRounds,
      swissBaseLayout,
      upcomingSwissCols,
      upcomingSwissSet: new Set(upcomingSwissNums),
      swissZoneWidth,
      swissZoneBodyHeight,
      treeData,
      arenaLayout,
      classicLayout,
      classicColWidth,
      classicColGap,
      classicProjectedById,
    };
  }, [
    snapshot,
    tournament,
    activeParticipants,
    names,
    seedByParticipantId,
    matchesById,
  ]);

  const championRow =
    completed && snapshot
      ? snapshot.standings.find((row) => row.rank === 1) ?? null
      : null;
  const championName = championRow?.display_name ?? null;

  /* Determine effective primary dimensions for viewport fit-scaling. */
  const usingArena =
    layoutMode === "arena" &&
    stageModel !== null &&
    (stageModel.isSingleElim || stageModel.hasTopCut);

  const arenaCanvasWidth = stageModel?.arenaLayout?.width ?? 0;
  const arenaCanvasHeight = stageModel?.arenaLayout
    ? ARENA_HEADER_ROW + stageModel.arenaLayout.height
    : 0;
  const swissCanvasWidth = stageModel?.swissZoneWidth ?? 0;
  const swissCanvasHeight =
    stageModel && stageModel.swissZoneWidth > 0
      ? STAGE_HEADER_ROW + stageModel.swissZoneBodyHeight
      : 0;

  const classicHasChampionSlot =
    stageModel !== null &&
    stageModel.classicLayout.columns.length > 0 &&
    (stageModel.isSingleElim || stageModel.hasTopCut);
  const classicCanvasWidth = stageModel
    ? stageModel.classicLayout.width +
      (classicHasChampionSlot
        ? stageModel.classicColGap + stageModel.classicColWidth
        : 0)
    : 0;
  const classicCanvasHeight = stageModel
    ? STAGE_HEADER_ROW + stageModel.classicLayout.height
    : 0;

  const isTwoZoneArena =
    usingArena &&
    stageModel !== null &&
    stageModel.hasTopCut &&
    swissCanvasWidth > 0 &&
    arenaCanvasWidth > 0;

  const fitTargetWidth = usingArena
    ? Math.max(arenaCanvasWidth, swissCanvasWidth)
    : stageModel?.isPureSwiss
      ? swissCanvasWidth
      : classicCanvasWidth;

  const fitTargetHeight = usingArena
    ? isTwoZoneArena
      ? arenaCanvasHeight + swissCanvasHeight + 56
      : arenaCanvasHeight
    : stageModel?.isPureSwiss
      ? swissCanvasHeight
      : classicCanvasHeight;

  /* ---- Fit-to-viewport scale for the bracket canvas (never upscales). ---- */
  useEffect(() => {
    const node = scrollerRef.current;
    if (!node || !stageModel || !snapshot || snapshot.tournament.state === "LOBBY") {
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
      const widthRatio = availableWidth / Math.max(1, fitTargetWidth);
      const heightRatio = availableHeight / Math.max(1, fitTargetHeight);
      const raw = isTwoZoneArena
        ? Math.min(1, widthRatio, Math.max(0.84, heightRatio))
        : Math.min(1, widthRatio, heightRatio);
      const next = Math.max(0.74, Math.round(raw * 100) / 100);
      setFitScale((previous) => (Math.abs(previous - next) < 0.01 ? previous : next));
    };
    compute();
    const observer = new ResizeObserver(compute);
    observer.observe(node);
    return () => observer.disconnect();
  }, [stageModel, snapshot, fitTargetWidth, fitTargetHeight, isTwoZoneArena]);

  /* ---- Masthead: full chrome, toolbar-light, or hidden. ---- */
  const masthead = tournament && !hideMasthead ? (
    <header className="masthead masthead--minimal">
      <div className="masthead-left">
        <a className="brand-mark" href="/" aria-label="HomeBracket home">
          HOME<span>BRACKET</span>
        </a>
        <h1>{tournament.name}</h1>
        <span className="pill pill--round">
          {formatLabel(tournament.format, tournament.top_cut_size)} · R{tournament.current_round}/{tournament.round_count}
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
            <div className="layout-mode-toggle" role="group" aria-label="Bracket layout mode">
              <button
                type="button"
                className={"layout-mode-toggle__btn" + (layoutMode === "arena" ? " is-active" : "")}
                aria-pressed={layoutMode === "arena"}
                onClick={() => setLayoutMode("arena")}
              >
                Arena
              </button>
              <button
                type="button"
                className={"layout-mode-toggle__btn" + (layoutMode === "classic" ? " is-active" : "")}
                aria-pressed={layoutMode === "classic"}
                onClick={() => setLayoutMode("classic")}
              >
                Classic
              </button>
            </div>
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

  /* ---- Render helpers for Arena Tree, Swiss Qualifier Zone, and Classic Board ---- */
  const renderSeedAndVsOverlays = (box: BracketCardBox, match: MatchView) => {
    if (match.seats.length === 0 || match.status === "BYE") return null;
    const sortedSeats = [...match.seats].sort((a, b) => a.slot - b.slot);
    const headerH = MATCH_HEADER_HEIGHTS[box.tier];
    const seatH = MATCH_SEAT_HEIGHTS[box.tier];
    return (
      <>
        {sortedSeats.map((seat) => {
          const seed = seedByParticipantId.get(seat.participant_id);
          if (seed === undefined) return null;
          const badgeH = box.tier === "mini" ? 18 : 22;
          const top = box.y + headerH + seat.slot * seatH + (seatH - badgeH) / 2;
          return (
            <span
              key={`seed-overlay:${box.matchId}:${seat.slot}`}
              className="seat-seed-badge seat-seed-badge--overlay"
              data-seed={seed}
              data-tier={box.tier}
              aria-hidden="true"
              style={{
                position: "absolute",
                left: box.x + 8,
                top,
              }}
            >
              #{seed}
            </span>
          );
        })}
        {sortedSeats.length === 2 ? (
          <span
            key={`vs-overlay:${box.matchId}`}
            className="arena-vs-badge"
            data-tier={box.tier}
            aria-hidden="true"
            style={{
              position: "absolute",
              left: box.x + box.width / 2,
              top: box.y + headerH + seatH,
            }}
          >
            VS
          </span>
        ) : null}
      </>
    );
  };

  const renderArenaTreeZone = () => {
    if (!stageModel || !stageModel.arenaLayout || !stageModel.treeData) return null;
    const arena = stageModel.arenaLayout;
    const projectedById = stageModel.treeData.projectedById;
    const isProjectedTree = stageModel.treeData.isProjectedTree;

    const leftCols = arena.columns.filter((c) => c.side === "left");
    const centerCol = arena.columns.find((c) => c.side === "center") ?? null;
    const rightCols = arena.columns.filter((c) => c.side === "right");

    const leftSpan =
      leftCols.length > 0
        ? {
            x: leftCols[0]!.x,
            width:
              leftCols[leftCols.length - 1]!.x +
              leftCols[leftCols.length - 1]!.width -
              leftCols[0]!.x,
          }
        : arena.seedLanes.some((l) => l.side === "left")
          ? { x: 0, width: arena.seedLanes[0]!.width }
          : null;

    const rightSpan =
      rightCols.length > 0
        ? {
            x: rightCols[0]!.x,
            width:
              rightCols[rightCols.length - 1]!.x +
              rightCols[rightCols.length - 1]!.width -
              rightCols[0]!.x,
          }
        : arena.seedLanes.some((l) => l.side === "right")
          ? {
              x: arena.width - (arena.seedLanes[0]?.width ?? 56),
              width: arena.seedLanes[0]?.width ?? 56,
            }
          : null;

    // Paint inactive elbows first and advancing winner elbows on top so gold/mint
    // trails never get occluded at shared merge midpoints.
    const sortedElbows = [...arena.elbows].sort((a, b) => {
      const aWon = isAdvancingMatch(matchesById.get(a.fromMatchId)) ? 1 : 0;
      const bWon = isAdvancingMatch(matchesById.get(b.fromMatchId)) ? 1 : 0;
      return aWon - bWon;
    });

    const zoneTitle =
      stageModel.hasTopCut
        ? isProjectedTree
          ? `CHAMPIONSHIP TOP ${tournament?.top_cut_size ?? 4} ARENA · PROJECTED BRACKET`
          : `CHAMPIONSHIP TOP ${tournament?.top_cut_size ?? 4} ARENA`
        : null;

    return (
      <div
        className={
          "stage-zone stage-zone--arena" +
          (isProjectedTree ? " stage-zone--projected" : "")
        }
        data-zone="arena"
      >
        {zoneTitle ? (
          <div className="stage-zone-banner stage-zone-banner--gold">
            <span className="stage-zone-banner__title">{zoneTitle}</span>
            <span className="stage-zone-banner__meta">
              {isProjectedTree
                ? "LIVE CUT PROJECTION FROM STANDINGS"
                : completed
                  ? "CHAMPION CROWNED"
                  : "ELIMINATION FINALS"}
            </span>
          </div>
        ) : null}
        <div
          className="stage-fit"
          style={{
            width: arenaCanvasWidth * fitScale,
            height: arenaCanvasHeight * fitScale,
          }}
        >
          <div
            className="bracket-canvas bracket-canvas--arena"
            data-layout-rev={arena.layoutRev}
            style={{
              width: arenaCanvasWidth,
              height: arenaCanvasHeight,
              transform: `scale(${fitScale})`,
              transformOrigin: "top left",
            }}
          >
            {/* Block A / Grand Final / Block B NCAA x DBZ Tenkaichi banners */}
            {leftSpan ? (
              <div
                className="arena-block-badge arena-block-badge--left"
                style={{
                  position: "absolute",
                  left: leftSpan.x,
                  top: ARENA_BLOCK_ROW_TOP,
                  width: leftSpan.width,
                }}
              >
                BLOCK A
              </div>
            ) : null}
            {centerCol ? (
              <div
                className="arena-block-badge arena-block-badge--center"
                style={{
                  position: "absolute",
                  left: centerCol.x,
                  top: ARENA_BLOCK_ROW_TOP,
                  width: centerCol.width,
                }}
              >
                ★ GRAND FINAL ★
              </div>
            ) : null}
            {rightSpan ? (
              <div
                className="arena-block-badge arena-block-badge--right"
                style={{
                  position: "absolute",
                  left: rightSpan.x,
                  top: ARENA_BLOCK_ROW_TOP,
                  width: rightSpan.width,
                }}
              >
                BLOCK B
              </div>
            ) : null}

            {/* Round headers per Arena column */}
            {arena.columns.map((column) => {
              const round = column.roundId ? roundsById.get(column.roundId) : undefined;
              const tableau: CardTableau =
                column.side === "center"
                  ? "gold"
                  : column.side === "left"
                    ? column.roundIndex % 2 === 0
                      ? "cyan"
                      : "gold"
                    : column.roundIndex % 2 === 0
                      ? "pink"
                      : "purple";
              return (
                <div
                  key={`arena-col:${column.columnIndex}`}
                  className={
                    `round-header round-header--${tableau}` +
                    (!round ? " round-header--projected" : "")
                  }
                  data-stage={column.stage}
                  data-tableau={tableau}
                  data-side={column.side}
                  style={{
                    position: "absolute",
                    left: column.x,
                    top: ARENA_ROUND_HEADER_TOP,
                    width: column.width,
                  }}
                >
                  <span className="round-header__title">{arenaColumnHeading(column)}</span>
                  <span className="round-header__meta">
                    <small>
                      {column.cardCount} {column.cardCount === 1 ? "MATCH" : "MATCHES"}
                      {round?.status === "COMPLETED"
                        ? " · DONE"
                        : round?.status === "ACTIVE"
                          ? " · LIVE"
                          : !round
                            ? " · PROJ"
                            : ""}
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
              className="bracket-card-layer bracket-card-layer--arena bracket-card-layer--seeded"
              style={{
                position: "absolute",
                left: 0,
                top: ARENA_HEADER_ROW,
                width: arena.width,
                height: arena.height,
              }}
            >
              <svg
                className="bracket-connectors"
                viewBox={`0 0 ${arena.width} ${arena.height}`}
                aria-hidden="true"
                focusable="false"
              >
                {sortedElbows.map((elbow) => {
                  const won = isAdvancingMatch(matchesById.get(elbow.fromMatchId));
                  return (
                    <path
                      key={`elbow:${elbow.fromMatchId}:${elbow.toMatchId}`}
                      className={won ? "bracket-elbow bracket-elbow--won" : "bracket-elbow"}
                      data-side={elbow.side}
                      d={elbow.path}
                      stroke="var(--connector-stroke)"
                      strokeWidth={3}
                    />
                  );
                })}
                {arena.seedLanes.map((lane) => (
                  <path
                    key={`lane:${lane.order}`}
                    className="bracket-seed-path"
                    data-side={lane.side}
                    d={lane.path}
                    stroke="var(--connector-stroke)"
                    strokeWidth={3}
                  />
                ))}
              </svg>

              {/* Separate throne link SVG so .bracket-connectors path counts stay strictly match/lane elbows */}
              {arena.throne ? (
                <svg
                  className="arena-throne-connector"
                  viewBox={`0 0 ${arena.width} ${arena.height}`}
                  aria-hidden="true"
                  focusable="false"
                >
                  <path
                    className={
                      completed
                        ? "arena-throne-connector__path bracket-elbow--won"
                        : "arena-throne-connector__path"
                    }
                    d={arena.throne.path}
                  />
                </svg>
              ) : null}

              {/* Elevated Champion Crown / Throne directly above the Center Grand Final */}
              {arena.throne ? (
                completed && championName ? (
                  <section
                    className="champion-plaque champion-plaque--throne champion-plaque--arena"
                    role="status"
                    aria-label="Champion"
                    style={{
                      position: "absolute",
                      left: arena.throne.x,
                      top: arena.throne.y,
                      width: arena.throne.width,
                      height: arena.throne.height,
                    }}
                  >
                    <span className="champion-plaque__crown" aria-hidden="true">♛</span>
                    <span className="eyebrow">TOURNAMENT CHAMPION</span>
                    <h2>THRONE!</h2>
                    <p className="champion-name">{championName}</p>
                  </section>
                ) : (
                  <section
                    className="champion-plaque champion-plaque--tbd champion-plaque--arena"
                    aria-label="Champion"
                    style={{
                      position: "absolute",
                      left: arena.throne.x,
                      top: arena.throne.y,
                      width: arena.throne.width,
                      height: arena.throne.height,
                    }}
                  >
                    <span className="champion-plaque__crown champion-plaque__crown--tbd" aria-hidden="true">
                      ♛
                    </span>
                    <span className="eyebrow">TOURNAMENT CHAMPION</span>
                    <h2 aria-hidden="true">?</h2>
                    <p className="champion-name">TBD CHAMPION</p>
                  </section>
                )
              ) : null}

              {arena.seedLanes.map((lane) => (
                <span
                  key={`chip:${lane.order}`}
                  className="seed-chip"
                  data-seed={lane.seed}
                  data-side={lane.side}
                  style={{ position: "absolute", left: lane.x, top: lane.y }}
                >
                  {lane.label}
                </span>
              ))}

              {arena.cards.map((box) => {
                const realMatch = matchesById.get(box.matchId);
                const column = arena.columns[box.columnIndex];
                if (realMatch) {
                  return (
                    <div key={box.matchId} className="arena-card-anchor">
                      <MatchCard
                        match={realMatch}
                        box={box}
                        tier={box.tier}
                        names={names}
                        columnLabel={column ? arenaColumnHeading(column) : undefined}
                        initialOpen={initialOpenMatchId === box.matchId}
                        onSelect={onMatchSelect}
                        selected={selectedMatchId === box.matchId}
                      />
                      {renderSeedAndVsOverlays(box, realMatch)}
                    </div>
                  );
                }
                const projected = projectedById.get(box.matchId);
                if (!projected) return null;
                return (
                  <ProjectedMatchCard
                    key={box.matchId}
                    spec={projected}
                    x={box.x}
                    y={box.y}
                    width={box.width}
                    tier={box.tier}
                  />
                );
              })}
            </div>
          </div>
        </div>
      </div>
    );
  };

  const renderSwissQualifierZone = () => {
    if (!stageModel || stageModel.swissZoneWidth <= 0) return null;
    const swissLayout = stageModel.swissBaseLayout;
    const upcomingCols = stageModel.upcomingSwissCols;
    const totalRoundsLabel = Math.max(
      stageModel.swissRounds.length + upcomingCols.length,
      tournament?.round_count ?? 0,
    );
    const layoutRev = [
      swissLayout?.layoutRev ?? "SWISS_TOP_CUT",
      upcomingCols.map((c) => `UPCOMING:${c.roundNumber}:${c.matches.length}`).join("|"),
    ]
      .filter(Boolean)
      .join("|");

    return (
      <div className="stage-zone stage-zone--swiss" data-zone="swiss">
        {stageModel.hasTopCut ? (
          <div className="stage-zone-banner stage-zone-banner--cyan">
            <span className="stage-zone-banner__title">
              SWISS QUALIFIER ROUNDS · {totalRoundsLabel} {totalRoundsLabel === 1 ? "ROUND" : "ROUNDS"}
            </span>
            <span className="stage-zone-banner__meta">
              {stageModel.topCutStarted || completed
                ? "QUALIFIERS COMPLETE"
                : `TOP ${tournament?.top_cut_size ?? 4} ADVANCE TO CHAMPIONSHIP ARENA`}
            </span>
          </div>
        ) : null}
        <div
          className="stage-fit"
          style={{
            width: swissCanvasWidth * fitScale,
            height: swissCanvasHeight * fitScale,
          }}
        >
          <div
            className="bracket-canvas bracket-canvas--swiss"
            data-layout-rev={layoutRev}
            style={{
              width: swissCanvasWidth,
              height: swissCanvasHeight,
              transform: `scale(${fitScale})`,
              transformOrigin: "top left",
            }}
          >
            {swissLayout?.columns.map((column) => {
              const round = column.roundId ? roundsById.get(column.roundId) : undefined;
              const tableau = CARD_TABLEAUS[column.roundIndex % CARD_TABLEAUS.length];
              return (
                <div
                  key={`swiss-col:${column.roundIndex}`}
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
                      {round?.status === "COMPLETED"
                        ? " · DONE"
                        : round?.status === "ACTIVE"
                          ? " · LIVE"
                          : ""}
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

            {swissLayout ? (
              <div
                className="bracket-card-layer"
                style={{
                  position: "absolute",
                  left: 0,
                  top: STAGE_HEADER_ROW,
                  width: swissLayout.width,
                  height: swissLayout.height,
                }}
              >
                {swissLayout.cards.map((box) => {
                  const match = matchesById.get(box.matchId);
                  if (!match) return null;
                  const column = swissLayout.columns[box.roundIndex];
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
            ) : null}

            {/* Pre-drawn dashed upcoming Swiss round columns */}
            {upcomingCols.map((col) => (
              <div
                key={`upcoming-swiss:${col.roundNumber}`}
                className="round-col round-col--upcoming"
                data-upcoming="true"
                data-round-number={col.roundNumber}
                style={{
                  position: "absolute",
                  left: col.x,
                  top: 0,
                  width: col.width,
                  height: swissCanvasHeight,
                }}
              >
                <div
                  className="round-header round-header--upcoming"
                  data-stage="SWISS"
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    width: col.width,
                  }}
                >
                  <span className="round-header__title">
                    ROUND {col.roundNumber} - UPCOMING
                  </span>
                  <span className="round-header__meta">
                    <small>
                      {col.matches.length} MATCHES · UPCOMING
                    </small>
                  </span>
                </div>
                <div
                  className="round-col__upcoming-cards"
                  style={{
                    position: "absolute",
                    left: 0,
                    top: STAGE_HEADER_ROW,
                    width: col.width,
                  }}
                >
                  {col.matches.map((proj, idx) => (
                    <ProjectedMatchCard
                      key={proj.id}
                      spec={proj}
                      x={0}
                      y={idx * (col.cardHeight + col.matchGap)}
                      width={col.width}
                      tier={col.tier}
                    />
                  ))}
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>
    );
  };

  const renderClassicBoard = () => {
    if (!stageModel) return null;
    const classic = stageModel.classicLayout;
    const colWidth = stageModel.classicColWidth;
    const colGap = stageModel.classicColGap;
    const finalColumn =
      classic.columns.length > 0
        ? classic.columns[classic.columns.length - 1]
        : null;
    const finalCards = finalColumn
      ? classic.cards.filter((card) => card.roundIndex === finalColumn.roundIndex)
      : [];
    const finalCenterY =
      finalCards.length > 0
        ? finalCards.reduce((sum, card) => sum + card.centerY, 0) / finalCards.length
        : 0;
    const championTop = STAGE_HEADER_ROW + Math.max(0, finalCenterY - CHAMPION_PLAQUE_HALF);

    const sortedElbows = [...classic.elbows].sort((a, b) => {
      const aWon = isAdvancingMatch(matchesById.get(a.fromMatchId)) ? 1 : 0;
      const bWon = isAdvancingMatch(matchesById.get(b.fromMatchId)) ? 1 : 0;
      return aWon - bWon;
    });

    return (
      <div
        className="stage-fit"
        style={{
          width: classicCanvasWidth * fitScale,
          height: classicCanvasHeight * fitScale,
        }}
      >
        <div
          className="bracket-canvas bracket-canvas--classic"
          data-layout-rev={classic.layoutRev}
          style={{
            width: classicCanvasWidth,
            height: classicCanvasHeight,
            transform: `scale(${fitScale})`,
            transformOrigin: "top left",
          }}
        >
          {classic.columns.map((column) => {
            const round = column.roundId ? roundsById.get(column.roundId) : undefined;
            const isUpcomingSwiss =
              column.stage === "SWISS" &&
              stageModel.upcomingSwissSet.has(column.roundNumber);
            const tableau = CARD_TABLEAUS[column.roundIndex % CARD_TABLEAUS.length];
            const heading = isUpcomingSwiss
              ? `ROUND ${column.roundNumber} - UPCOMING`
              : columnHeading(column);
            return (
              <div
                key={column.roundIndex}
                className={
                  `round-header round-header--${tableau}` +
                  (isUpcomingSwiss
                    ? " round-header--upcoming round-col--upcoming"
                    : !round
                      ? " round-header--projected"
                      : "")
                }
                data-stage={column.stage}
                data-tableau={tableau}
                data-upcoming={isUpcomingSwiss ? "true" : undefined}
                style={{
                  position: "absolute",
                  left: column.x,
                  top: 0,
                  width: column.width,
                }}
              >
                <span className="round-header__title">{heading}</span>
                <span className="round-header__meta">
                  <small>
                    {column.cardCount} MATCHES
                    {round?.status === "COMPLETED"
                      ? " · DONE"
                      : round?.status === "ACTIVE"
                        ? " · LIVE"
                        : isUpcomingSwiss
                          ? " · UPCOMING"
                          : !round
                            ? " · PROJ"
                            : ""}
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
            className="bracket-card-layer bracket-card-layer--seeded"
            style={{
              position: "absolute",
              left: 0,
              top: STAGE_HEADER_ROW,
              width: classic.width,
              height: classic.height,
            }}
          >
            <svg
              className="bracket-connectors"
              viewBox={`0 0 ${classic.width} ${classic.height}`}
              aria-hidden="true"
              focusable="false"
            >
              {sortedElbows.map((elbow) => {
                const won = isAdvancingMatch(matchesById.get(elbow.fromMatchId));
                return (
                  <path
                    key={`elbow:${elbow.fromMatchId}:${elbow.toMatchId}`}
                    className={won ? "bracket-elbow bracket-elbow--won" : "bracket-elbow"}
                    d={elbow.path}
                    stroke="var(--connector-stroke)"
                    strokeWidth={3}
                  />
                );
              })}
              {classic.seedLanes.map((lane) => (
                <path
                  key={`lane:${lane.order}`}
                  d={lane.path}
                  stroke="var(--connector-stroke)"
                  strokeWidth={3}
                />
              ))}
            </svg>

            {classic.seedLanes.map((lane) => (
              <span
                key={`chip:${lane.order}`}
                className="seed-chip"
                data-seed={lane.seed}
                style={{ position: "absolute", left: lane.x, top: lane.y }}
              >
                {lane.label}
              </span>
            ))}

            {classic.cards.map((box) => {
              const realMatch = matchesById.get(box.matchId);
              const column = classic.columns[box.roundIndex];
              if (realMatch) {
                const showElimDecor =
                  box.stage === "ELIMINATION" || box.stage === "TOP_CUT";
                return (
                  <div key={box.matchId} className="arena-card-anchor">
                    <MatchCard
                      match={realMatch}
                      box={box}
                      tier={box.tier}
                      names={names}
                      columnLabel={column ? columnHeading(column) : undefined}
                      initialOpen={initialOpenMatchId === box.matchId}
                      onSelect={onMatchSelect}
                      selected={selectedMatchId === box.matchId}
                    />
                    {showElimDecor ? renderSeedAndVsOverlays(box, realMatch) : null}
                  </div>
                );
              }
              const projected = stageModel.classicProjectedById.get(box.matchId);
              if (!projected) return null;
              return (
                <ProjectedMatchCard
                  key={box.matchId}
                  spec={projected}
                  x={box.x}
                  y={box.y}
                  width={box.width}
                  tier={box.tier}
                />
              );
            })}
          </div>

          {classicHasChampionSlot ? (
            completed && championName ? (
              <section
                className="champion-plaque champion-plaque--throne"
                role="status"
                aria-label="Champion"
                style={{
                  position: "absolute",
                  left: classic.width + colGap,
                  top: championTop,
                  width: colWidth,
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
                  left: classic.width + colGap,
                  top: championTop,
                  width: colWidth,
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
    );
  };

  /* ---- Loading / empty ---- */
  const isEmpty = !snapshot || !stageModel;
  const isLobby = tournament?.state === "LOBBY";
  const StageLandmark = embedded ? "div" : "main";

  return (
    <section
      className="bracket-stage backplate"
      data-backplate={backplate}
      data-layout-mode={layoutMode}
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
                  <p className="lobby-join__format">
                    {[
                      formatLabel(tournament.format, tournament.top_cut_size),
                      `${tournament.round_count} ROUND${tournament.round_count === 1 ? "" : "S"}`,
                      tournament.top_cut_size ? `TOP ${tournament.top_cut_size}` : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </p>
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
                {usingArena ? (
                  stageModel.isSingleElim ? (
                    renderArenaTreeZone()
                  ) : stageModel.topCutStarted || completed ? (
                    <div className="stage-zones stage-zones--finals-first">
                      {renderArenaTreeZone()}
                      {renderSwissQualifierZone()}
                    </div>
                  ) : (
                    <div className="stage-zones stage-zones--swiss-first">
                      {renderSwissQualifierZone()}
                      {renderArenaTreeZone()}
                    </div>
                  )
                ) : stageModel.isPureSwiss ? (
                  renderSwissQualifierZone()
                ) : (
                  renderClassicBoard()
                )}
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
