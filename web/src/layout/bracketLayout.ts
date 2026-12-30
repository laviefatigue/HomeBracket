import type { RoundStage, TournamentFormat } from "../contracts";

/**
 * Pure deterministic bracket layout.
 *
 * Geometry depends on (format, round structure) only — never on match status,
 * submissions, winners or timestamps. A state change can therefore never move
 * a card (HB-BAN-02) and connectors recompute only on structural change
 * (HB-BAN-03).
 */

export const MATCH_CARD_HEIGHTS = {
  full: 188,
  compact: 158,
  mini: 128,
} as const;
export type MatchTier = keyof typeof MATCH_CARD_HEIGHTS;
export const MATCH_TIERS: readonly MatchTier[] = ["full", "compact", "mini"];

export const MATCH_HEADER_HEIGHTS = {
  full: 36,
  compact: 30,
  mini: 24,
} as const;

export const MATCH_SEAT_HEIGHTS = {
  full: 48,
  compact: 42,
  mini: 34,
} as const;

export const MATCH_STRIP_HEIGHTS = {
  full: 44,
  compact: 36,
  mini: 30,
} as const;

/** A status strip exists in every card in every state; 44px on the full tier. */
export const RESERVED_STATUS_STRIP_HEIGHT = MATCH_STRIP_HEIGHTS.full;

export const ROUND_COLUMN_WIDTH = 236;
export const COLUMN_GAP = 24;
export const MATCH_GAP = 24;
export const SEED_CHIP_WIDTH = 56;
export const SEED_CHIP_HEIGHT = 28;
export const SEED_CHIP_GAP = 8;
export const SEED_LANE_SPREAD = 24;

/** Official orthogonal connector grammar: M x y followed by H / V segments only. */
export const ORTHOGONAL_PATH_PATTERN = /^M\s+-?[\d.]+\s+-?[\d.]+(\s+[HV]\s+-?[\d.]+)*$/;

export interface BracketMatchStructure {
  id: string;
  match_index?: number;
  next_match_id?: string | null;
  next_slot?: 0 | 1 | null;
}

export interface BracketRoundStructure {
  id?: string;
  number?: number;
  stage: RoundStage;
  matches: readonly BracketMatchStructure[];
}

export interface BracketLayoutOptions {
  columnWidth?: number;
  columnGap?: number;
  matchGap?: number;
  /** Force one tier; otherwise each column picks its tier from its card count. */
  tier?: MatchTier;
  seedChipWidth?: number;
  seedChipHeight?: number;
  seedChipGap?: number;
  seedLaneSpread?: number;
}

export interface BracketCardBox {
  matchId: string;
  roundId: string | null;
  roundNumber: number;
  roundIndex: number;
  stage: RoundStage;
  matchIndex: number;
  x: number;
  y: number;
  width: number;
  height: number;
  tier: MatchTier;
  centerX: number;
  centerY: number;
}

export interface BracketElbow {
  fromMatchId: string;
  toMatchId: string;
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  midX: number;
  path: string;
}

export interface SeedLane {
  /** Seed number from the bracket seed order (1..N). */
  seed: number;
  /** Position in the ordered lane block (0..N-1). */
  order: number;
  label: string;
  targetMatchId: string;
  targetSlot: 0 | 1;
  x: number;
  y: number;
  width: number;
  height: number;
  centerX: number;
  centerY: number;
  path: string;
}

export interface BracketColumn {
  roundIndex: number;
  roundId: string | null;
  roundNumber: number;
  stage: RoundStage;
  x: number;
  width: number;
  cardHeight: number;
  tier: MatchTier;
  cardCount: number;
}

export interface BracketLayout {
  format: TournamentFormat;
  cards: BracketCardBox[];
  elbows: BracketElbow[];
  seedLanes: SeedLane[];
  columns: BracketColumn[];
  width: number;
  height: number;
  /** Changes only when round/match structure changes. */
  layoutRev: string;
}

/** Tier from cards-per-column: ≤3 full (188), 4–6 compact (158), ≥7 mini (128).
 *  A 4-card column drops to compact so all four tables fit inside a 1440x900
 *  TV viewport (4 x 158 + 3 x 24 = 704px of cards + 68px header row). */
export function selectMatchTier(cardCount: number): MatchTier {
  if (cardCount <= 3) return "full";
  if (cardCount <= 6) return "compact";
  return "mini";
}

/**
 * Balanced serpentine bracket order (C15):
 * n=4 -> [1,4,2,3] (1v4, 2v3); n=8 -> [1,8,4,5,2,7,3,6].
 */
export function bracketSeedOrder(fieldSize: number): number[] {
  if (!Number.isInteger(fieldSize) || fieldSize < 1) return [];
  if (fieldSize === 1) return [1];
  if (fieldSize % 2 !== 0) return Array.from({ length: fieldSize }, (_, i) => i + 1);
  const half = bracketSeedOrder(fieldSize / 2);
  const order: number[] = [];
  for (const seed of half) {
    order.push(seed, fieldSize + 1 - seed);
  }
  return order;
}

export function formatLayoutNumber(value: number): string {
  if (!Number.isFinite(value)) return "0";
  const rounded = Math.round(value * 100) / 100;
  return String(Object.is(rounded, -0) ? 0 : rounded);
}

function elbowPath(x0: number, y0: number, midX: number, y1: number, x1: number): string {
  return `M ${formatLayoutNumber(x0)} ${formatLayoutNumber(y0)} H ${formatLayoutNumber(midX)} V ${formatLayoutNumber(y1)} H ${formatLayoutNumber(x1)}`;
}

function isTreeStage(format: TournamentFormat, stage: RoundStage): boolean {
  if (format === "SINGLE_ELIMINATION") return stage === "ELIMINATION";
  return stage === "TOP_CUT";
}

interface WorkingCard {
  box: BracketCardBox;
  input: BracketMatchStructure;
}

function orderedRounds(
  rounds: readonly BracketRoundStructure[],
): BracketRoundStructure[] {
  return rounds
    .map((round, index) => ({ round, index }))
    .sort((a, b) => {
      const an = a.round.number;
      const bn = b.round.number;
      if (typeof an === "number" && typeof bn === "number" && an !== bn) {
        return an - bn;
      }
      return a.index - b.index;
    })
    .map((entry) => entry.round);
}

function orderedMatches(
  matches: readonly BracketMatchStructure[],
): BracketMatchStructure[] {
  return matches
    .map((match, index) => ({ match, index }))
    .sort((a, b) => {
      const ai = a.match.match_index ?? a.index;
      const bi = b.match.match_index ?? b.index;
      if (ai !== bi) return ai - bi;
      return a.match.id.localeCompare(b.match.id) || a.index - b.index;
    })
    .map((entry) => entry.match);
}

function findFeeders(
  previous: readonly WorkingCard[],
  current: WorkingCard,
  currentIndex: number,
): WorkingCard[] {
  const previousHasLinks = previous.some(
    (card) => typeof card.input.next_match_id === "string" && card.input.next_match_id.length > 0,
  );
  if (previousHasLinks) {
    return previous.filter((card) => card.input.next_match_id === current.box.matchId);
  }
  // Structural binary fallback for fixtures without next_match_id links.
  const feeders: WorkingCard[] = [];
  const first = previous[currentIndex * 2];
  const second = previous[currentIndex * 2 + 1];
  if (first) feeders.push(first);
  if (second) feeders.push(second);
  return feeders;
}

export function computeBracketLayout(
  format: TournamentFormat,
  rounds: readonly BracketRoundStructure[],
  options: BracketLayoutOptions = {},
): BracketLayout {
  const columnWidth = options.columnWidth ?? ROUND_COLUMN_WIDTH;
  const columnGap = options.columnGap ?? COLUMN_GAP;
  const matchGap = options.matchGap ?? MATCH_GAP;
  const chipWidth = options.seedChipWidth ?? SEED_CHIP_WIDTH;
  const chipHeight = options.seedChipHeight ?? SEED_CHIP_HEIGHT;
  const chipGap = options.seedChipGap ?? SEED_CHIP_GAP;
  const spread = options.seedLaneSpread ?? SEED_LANE_SPREAD;

  const ordered = orderedRounds(rounds);
  const working: WorkingCard[][] = [];
  const columns: BracketColumn[] = [];
  const columnX: number[] = [];
  const laneColumnX: Array<number | null> = [];
  const tierByRound: MatchTier[] = [];

  let cursorX = 0;
  for (let roundIndex = 0; roundIndex < ordered.length; roundIndex += 1) {
    const round = ordered[roundIndex]!;
    const matches = orderedMatches(round.matches);
    const tier = options.tier ?? selectMatchTier(matches.length);
    tierByRound.push(tier);
    const cardHeight = MATCH_CARD_HEIGHTS[tier];

    const usesSeedLane =
      roundIndex > 0 &&
      format === "SWISS_TOP_CUT" &&
      round.stage === "TOP_CUT" &&
      ordered[roundIndex - 1]!.stage !== "TOP_CUT";

    if (roundIndex === 0) {
      cursorX = 0;
      columnX.push(0);
      laneColumnX.push(null);
    } else if (usesSeedLane) {
      const laneX = cursorX + columnWidth + columnGap;
      laneColumnX.push(laneX);
      cursorX = laneX + chipWidth + columnGap;
      columnX.push(cursorX);
    } else {
      laneColumnX.push(null);
      cursorX = cursorX + columnWidth + columnGap;
      columnX.push(cursorX);
    }

    const cards: WorkingCard[] = matches.map((match, matchIndex) => ({
      input: match,
      box: {
        matchId: match.id,
        roundId: round.id ?? null,
        roundNumber: round.number ?? roundIndex + 1,
        roundIndex,
        stage: round.stage,
        matchIndex,
        x: columnX[roundIndex]!,
        y: 0,
        width: columnWidth,
        height: cardHeight,
        tier,
        centerX: columnX[roundIndex]! + columnWidth / 2,
        centerY: 0,
      },
    }));
    working.push(cards);

    columns.push({
      roundIndex,
      roundId: round.id ?? null,
      roundNumber: round.number ?? roundIndex + 1,
      stage: round.stage,
      x: columnX[roundIndex]!,
      width: columnWidth,
      cardHeight,
      tier,
      cardCount: cards.length,
    });
  }

  // Place cards. Tree rounds align to the mean of their feeders; all other
  // rounds sit on the deterministic leaf pitch (tier height + gap).
  for (let roundIndex = 0; roundIndex < working.length; roundIndex += 1) {
    const round = ordered[roundIndex]!;
    const cards = working[roundIndex]!;
    const treeRound = isTreeStage(format, round.stage);
    const previousCards = working[roundIndex - 1];
    const previousRound = ordered[roundIndex - 1];
    const alignedToTree =
      treeRound &&
      roundIndex > 0 &&
      previousRound !== undefined &&
      previousCards !== undefined &&
      isTreeStage(format, previousRound.stage);

    for (let cardIndex = 0; cardIndex < cards.length; cardIndex += 1) {
      const card = cards[cardIndex]!;
      let y = cardIndex * (card.box.height + matchGap);
      if (alignedToTree) {
        const feeders = findFeeders(previousCards!, card, cardIndex);
        if (feeders.length > 0) {
          const mean =
            feeders.reduce((sum, feeder) => sum + feeder.box.centerY, 0) /
            feeders.length;
          y = mean - card.box.height / 2;
        }
      }
      card.box.y = y;
      card.box.centerY = y + card.box.height / 2;
      card.box.centerX = card.box.x + card.box.width / 2;
    }
  }

  // Orthogonal elbows between successive tree rounds.
  const elbows: BracketElbow[] = [];
  for (let roundIndex = 0; roundIndex < working.length; roundIndex += 1) {
    const round = ordered[roundIndex]!;
    if (roundIndex === 0 || !isTreeStage(format, round.stage)) continue;
    const previousRound = ordered[roundIndex - 1]!;
    if (!isTreeStage(format, previousRound.stage)) continue;
    const previousCards = working[roundIndex - 1]!;
    const cards = working[roundIndex]!;
    const previousColumnX = columnX[roundIndex - 1]!;
    const midX = previousColumnX + columnWidth + columnGap / 2;

    for (let cardIndex = 0; cardIndex < cards.length; cardIndex += 1) {
      const card = cards[cardIndex]!;
      const feeders = findFeeders(previousCards, card, cardIndex);
      for (const feeder of feeders) {
        const x0 = feeder.box.x + feeder.box.width;
        const y0 = feeder.box.centerY;
        const x1 = card.box.x;
        const y1 = card.box.centerY;
        elbows.push({
          fromMatchId: feeder.box.matchId,
          toMatchId: card.box.matchId,
          x0,
          y0,
          x1,
          y1,
          midX,
          path: elbowPath(x0, y0, midX, y1, x1),
        });
      }
    }
  }

  // Swiss -> Top-Cut seeding lanes. The two lane chips feeding a Top-Cut card
  // are placed symmetrically around its center, so card center = mean of the
  // two lane chip centers by construction.
  const seedLanes: SeedLane[] = [];
  for (let roundIndex = 0; roundIndex < working.length; roundIndex += 1) {
    const laneX = laneColumnX[roundIndex];
    if (laneX === null || laneX === undefined) continue;
    const cards = working[roundIndex]!;
    const fieldSize = cards.length * 2;
    const order = bracketSeedOrder(fieldSize);
    const midX = laneX + chipWidth + columnGap / 2;

    for (let cardIndex = 0; cardIndex < cards.length; cardIndex += 1) {
      const card = cards[cardIndex]!;
      for (let slotValue = 0; slotValue < 2; slotValue += 1) {
        const slot = slotValue as 0 | 1;
        const laneOrder = cardIndex * 2 + slot;
        const seed = order[laneOrder];
        if (seed === undefined) continue;
        const centerY = card.box.centerY + (slot === 0 ? -spread / 2 : spread / 2);
        const x = laneX;
        const y = centerY - chipHeight / 2;
        const header = MATCH_HEADER_HEIGHTS[card.box.tier];
        const seatHeight = MATCH_SEAT_HEIGHTS[card.box.tier];
        const targetSeatY = card.box.y + header + slot * seatHeight + seatHeight / 2;
        seedLanes.push({
          seed,
          order: laneOrder,
          label: `#${seed}`,
          targetMatchId: card.box.matchId,
          targetSlot: slot,
          x,
          y,
          width: chipWidth,
          height: chipHeight,
          centerX: x + chipWidth / 2,
          centerY,
          path: elbowPath(x + chipWidth, centerY, midX, targetSeatY, card.box.x),
        });
      }
    }
  }

  const allCards = working.flat();
  let width = 0;
  let height = 0;
  for (const card of allCards) {
    width = Math.max(width, card.box.x + card.box.width);
    height = Math.max(height, card.box.y + card.box.height);
  }
  for (const lane of seedLanes) {
    width = Math.max(width, lane.x + lane.width);
    height = Math.max(height, lane.y + lane.height);
  }

  const layoutRev = [
    format,
    ...ordered.map(
      (round) =>
        `${round.stage}:${round.matches.length}:${orderedMatches(round.matches)
          .map((match) => match.id)
          .join(",")}`,
    ),
  ].join("|");

  return {
    format,
    cards: allCards.map((card) => card.box),
    elbows,
    seedLanes,
    columns,
    width,
    height,
    layoutRev,
  };
}

/* ------------------------------------------------------------------ */
/* Symmetrical Mirrored NCAA / DBZ Tenkaichi Arena Bracket Layout      */
/* ------------------------------------------------------------------ */

export const ARENA_COLUMN_WIDTH = 216;
export const ARENA_COLUMN_GAP = 28;
export const ARENA_MATCH_GAP = 18;
export const ARENA_THRONE_HEIGHT = 112;
export const ARENA_THRONE_GAP = 18;

export type ArenaSide = "left" | "right" | "center";
export type ArenaBlockLabel = "BLOCK A" | "GRAND FINAL" | "BLOCK B";

export interface ArenaBracketLayoutOptions extends BracketLayoutOptions {
  /**
   * Include serpentine seed chips on the outer edges of Block A (left) and
   * Block B (right). Defaults to true for 1-round (2-player) trees and false
   * for multi-round trees unless explicitly specified (e.g. true for Top-Cut).
   */
  includeSeedLanes?: boolean;
  /** Dedicated Champion Crown / Throne height above the Grand Final card. */
  throneHeight?: number;
  /** Vertical gap between the Champion Throne and the Grand Final card. */
  throneGap?: number;
}

export interface ArenaCardBox extends BracketCardBox {
  columnIndex: number;
  side: ArenaSide;
}

export interface ArenaBracketElbow extends BracketElbow {
  side: ArenaSide;
}

export interface ArenaSeedLane extends SeedLane {
  side: "left" | "right";
}

export interface ArenaBracketColumn extends BracketColumn {
  columnIndex: number;
  side: ArenaSide;
  blockLabel: ArenaBlockLabel;
  /** Total matches across the entire logical round (both blocks combined). */
  roundCardCount: number;
}

export interface ArenaThroneBox {
  x: number;
  y: number;
  width: number;
  height: number;
  centerX: number;
  centerY: number;
  finalMatchId: string;
  /** Orthogonal vertical connector path from Grand Final top center to Throne bottom. */
  path: string;
}

export interface ArenaBracketLayout {
  cards: ArenaCardBox[];
  elbows: ArenaBracketElbow[];
  seedLanes: ArenaSeedLane[];
  columns: ArenaBracketColumn[];
  throne: ArenaThroneBox | null;
  width: number;
  height: number;
  /** Changes only when round/match structure or seed-lane inclusion changes. */
  layoutRev: string;
}

interface ArenaWorkingCard {
  box: ArenaCardBox;
  input: BracketMatchStructure;
}

function findArenaFeeders(
  previous: readonly ArenaWorkingCard[],
  current: ArenaWorkingCard,
  localIndex: number,
): ArenaWorkingCard[] {
  const previousHasLinks = previous.some(
    (card) => typeof card.input.next_match_id === "string" && card.input.next_match_id.length > 0,
  );
  if (previousHasLinks) {
    const linked = previous.filter((card) => card.input.next_match_id === current.box.matchId);
    if (linked.length > 0) return linked;
  }
  const feeders: ArenaWorkingCard[] = [];
  const first = previous[localIndex * 2];
  const second = previous[localIndex * 2 + 1];
  if (first) feeders.push(first);
  if (second) feeders.push(second);
  return feeders;
}

function findCenterWingFeeders(
  wingSemis: readonly ArenaWorkingCard[],
  centerCard: ArenaWorkingCard,
  centerIndex: number,
): ArenaWorkingCard[] {
  const wingHasLinks = wingSemis.some(
    (card) => typeof card.input.next_match_id === "string" && card.input.next_match_id.length > 0,
  );
  if (wingHasLinks) {
    const linked = wingSemis.filter((card) => card.input.next_match_id === centerCard.box.matchId);
    if (linked.length > 0) return linked;
  }
  const fallback = wingSemis[centerIndex];
  return fallback ? [fallback] : [...wingSemis];
}

/**
 * Pure deterministic symmetrical NCAA / DBZ Tenkaichi bracket layout for
 * 2, 4, 8, or 16-player elimination and Top-Cut trees.
 *
 * - Block A (top half of each feeder round) flows left -> right on the left wing.
 * - Center Stage holds the Grand Final aligned vertically between Left & Right
 *   Semifinals, with the Champion Crown / Throne anchor directly above it.
 * - Block B (bottom half of each feeder round) flows right -> left on the right wing.
 */
export function computeArenaBracketLayout(
  rounds: readonly BracketRoundStructure[],
  options: ArenaBracketLayoutOptions = {},
): ArenaBracketLayout {
  const ordered = orderedRounds(rounds);
  const roundCount = ordered.length;
  if (roundCount === 0) {
    return {
      cards: [],
      elbows: [],
      seedLanes: [],
      columns: [],
      throne: null,
      width: 0,
      height: 0,
      layoutRev: "ARENA:empty",
    };
  }

  const columnWidth = options.columnWidth ?? ARENA_COLUMN_WIDTH;
  const columnGap = options.columnGap ?? ARENA_COLUMN_GAP;
  const matchGap = options.matchGap ?? ARENA_MATCH_GAP;
  const chipWidth = options.seedChipWidth ?? SEED_CHIP_WIDTH;
  const chipHeight = options.seedChipHeight ?? SEED_CHIP_HEIGHT;
  const throneHeight = options.throneHeight ?? ARENA_THRONE_HEIGHT;
  const throneGap = options.throneGap ?? ARENA_THRONE_GAP;
  const includeSeedLanes = options.includeSeedLanes ?? roundCount === 1;

  const sideMargin = includeSeedLanes ? chipWidth + columnGap : 0;
  const columnCount = 2 * (roundCount - 1) + 1;
  const centerColumnIndex = roundCount - 1;
  const colX = (colIndex: number): number =>
    sideMargin + colIndex * (columnWidth + columnGap);

  const leftWing: ArenaWorkingCard[][] = [];
  const rightWing: ArenaWorkingCard[][] = [];
  let centerCards: ArenaWorkingCard[] = [];

  const leftColumns: ArenaBracketColumn[] = [];
  const rightColumnsByRound: ArenaBracketColumn[] = [];
  let centerColumn: ArenaBracketColumn | null = null;

  for (let roundIndex = 0; roundIndex < roundCount; roundIndex += 1) {
    const round = ordered[roundIndex]!;
    const matches = orderedMatches(round.matches);
    const roundNumber = round.number ?? roundIndex + 1;

    if (roundIndex === roundCount - 1) {
      const tier = options.tier ?? selectMatchTier(matches.length);
      const cardHeight = MATCH_CARD_HEIGHTS[tier];
      const x = colX(centerColumnIndex);
      centerCards = matches.map((match, matchIndex) => ({
        input: match,
        box: {
          matchId: match.id,
          roundId: round.id ?? null,
          roundNumber,
          roundIndex,
          columnIndex: centerColumnIndex,
          side: "center",
          stage: round.stage,
          matchIndex,
          x,
          y: 0,
          width: columnWidth,
          height: cardHeight,
          tier,
          centerX: x + columnWidth / 2,
          centerY: 0,
        },
      }));
      centerColumn = {
        columnIndex: centerColumnIndex,
        roundIndex,
        roundId: round.id ?? null,
        roundNumber,
        stage: round.stage,
        side: "center",
        blockLabel: "GRAND FINAL",
        x,
        width: columnWidth,
        cardHeight,
        tier,
        cardCount: centerCards.length,
        roundCardCount: matches.length,
      };
    } else {
      const half = Math.ceil(matches.length / 2);
      const leftMatches = matches.slice(0, half);
      const rightMatches = matches.slice(half);
      const maxSideCards = Math.max(leftMatches.length, rightMatches.length);
      const tier = options.tier ?? selectMatchTier(maxSideCards);
      const cardHeight = MATCH_CARD_HEIGHTS[tier];

      const leftColIndex = roundIndex;
      const rightColIndex = columnCount - 1 - roundIndex;
      const leftX = colX(leftColIndex);
      const rightX = colX(rightColIndex);

      const leftRoundCards: ArenaWorkingCard[] = leftMatches.map((match, localIdx) => ({
        input: match,
        box: {
          matchId: match.id,
          roundId: round.id ?? null,
          roundNumber,
          roundIndex,
          columnIndex: leftColIndex,
          side: "left",
          stage: round.stage,
          matchIndex: localIdx,
          x: leftX,
          y: 0,
          width: columnWidth,
          height: cardHeight,
          tier,
          centerX: leftX + columnWidth / 2,
          centerY: 0,
        },
      }));

      const rightRoundCards: ArenaWorkingCard[] = rightMatches.map((match, localIdx) => ({
        input: match,
        box: {
          matchId: match.id,
          roundId: round.id ?? null,
          roundNumber,
          roundIndex,
          columnIndex: rightColIndex,
          side: "right",
          stage: round.stage,
          matchIndex: half + localIdx,
          x: rightX,
          y: 0,
          width: columnWidth,
          height: cardHeight,
          tier,
          centerX: rightX + columnWidth / 2,
          centerY: 0,
        },
      }));

      leftWing.push(leftRoundCards);
      rightWing.push(rightRoundCards);

      leftColumns.push({
        columnIndex: leftColIndex,
        roundIndex,
        roundId: round.id ?? null,
        roundNumber,
        stage: round.stage,
        side: "left",
        blockLabel: "BLOCK A",
        x: leftX,
        width: columnWidth,
        cardHeight,
        tier,
        cardCount: leftRoundCards.length,
        roundCardCount: matches.length,
      });

      rightColumnsByRound.push({
        columnIndex: rightColIndex,
        roundIndex,
        roundId: round.id ?? null,
        roundNumber,
        stage: round.stage,
        side: "right",
        blockLabel: "BLOCK B",
        x: rightX,
        width: columnWidth,
        cardHeight,
        tier,
        cardCount: rightRoundCards.length,
        roundCardCount: matches.length,
      });
    }
  }

  // Vertical placement: outer opening rounds sit on deterministic leaf pitch;
  // inner rounds align to the exact mean centerY of their two feeders.
  if (roundCount === 1) {
    for (let i = 0; i < centerCards.length; i += 1) {
      const card = centerCards[i]!;
      const y = i * (card.box.height + matchGap);
      card.box.y = y;
      card.box.centerY = y + card.box.height / 2;
    }
  } else {
    for (let r = 0; r < roundCount - 1; r += 1) {
      for (const wing of [leftWing, rightWing]) {
        const current = wing[r]!;
        const previous = r > 0 ? wing[r - 1] : undefined;
        for (let i = 0; i < current.length; i += 1) {
          const card = current[i]!;
          let y = i * (card.box.height + matchGap);
          if (previous && previous.length > 0) {
            const feeders = findArenaFeeders(previous, card, i);
            if (feeders.length > 0) {
              const mean =
                feeders.reduce((sum, feeder) => sum + feeder.box.centerY, 0) /
                feeders.length;
              y = mean - card.box.height / 2;
            }
          }
          card.box.y = y;
          card.box.centerY = y + card.box.height / 2;
        }
      }
    }

    const leftSemis = leftWing[roundCount - 2] ?? [];
    const rightSemis = rightWing[roundCount - 2] ?? [];
    for (let i = 0; i < centerCards.length; i += 1) {
      const card = centerCards[i]!;
      const leftFeeders = findCenterWingFeeders(leftSemis, card, i);
      const rightFeeders = findCenterWingFeeders(rightSemis, card, i);
      const feeders = [...leftFeeders, ...rightFeeders];
      let y = i * (card.box.height + matchGap);
      if (feeders.length > 0) {
        const mean =
          feeders.reduce((sum, feeder) => sum + feeder.box.centerY, 0) /
          feeders.length;
        y = mean - card.box.height / 2;
      } else if (i > 0) {
        const prev = centerCards[i - 1]!;
        y = prev.box.y + prev.box.height + matchGap;
      }
      card.box.y = y;
      card.box.centerY = y + card.box.height / 2;
    }
  }

  // Reserve space above the Grand Final for the Champion Crown / Throne anchor
  // by shifting the whole tree uniformly (preserving 100% of feeder alignments).
  const allWorking: ArenaWorkingCard[] = [
    ...leftWing.flat(),
    ...centerCards,
    ...rightWing.flat(),
  ];
  const primaryFinal = centerCards[0] ?? null;
  if (primaryFinal && throneHeight > 0) {
    const minFinalY = throneHeight + throneGap;
    const shiftY = Math.max(0, minFinalY - primaryFinal.box.y);
    if (shiftY > 0) {
      for (const card of allWorking) {
        card.box.y += shiftY;
        card.box.centerY += shiftY;
      }
    }
  }

  const throne: ArenaThroneBox | null =
    primaryFinal && throneHeight > 0
      ? {
          x: primaryFinal.box.x,
          y: primaryFinal.box.y - throneGap - throneHeight,
          width: primaryFinal.box.width,
          height: throneHeight,
          centerX: primaryFinal.box.centerX,
          centerY: primaryFinal.box.y - throneGap - throneHeight / 2,
          finalMatchId: primaryFinal.box.matchId,
          path: elbowPath(
            primaryFinal.box.centerX,
            primaryFinal.box.y,
            primaryFinal.box.centerX,
            primaryFinal.box.y - throneGap,
            primaryFinal.box.centerX,
          ),
        }
      : null;

  // Orthogonal M-H-V-H connectors:
  // - Block A flows left -> right (side: "left")
  // - Block B flows right -> left (side: "right")
  // - Left & Right Semifinals enter left & right sides of Center Grand Final (side: "center")
  const elbows: ArenaBracketElbow[] = [];
  if (roundCount >= 2) {
    for (let r = 1; r < roundCount - 1; r += 1) {
      const prevLeft = leftWing[r - 1]!;
      const currLeft = leftWing[r]!;
      for (let i = 0; i < currLeft.length; i += 1) {
        const target = currLeft[i]!;
        const feeders = findArenaFeeders(prevLeft, target, i);
        for (const feeder of feeders) {
          const x0 = feeder.box.x + feeder.box.width;
          const y0 = feeder.box.centerY;
          const x1 = target.box.x;
          const y1 = target.box.centerY;
          const midX = (x0 + x1) / 2;
          elbows.push({
            fromMatchId: feeder.box.matchId,
            toMatchId: target.box.matchId,
            side: "left",
            x0,
            y0,
            x1,
            y1,
            midX,
            path: elbowPath(x0, y0, midX, y1, x1),
          });
        }
      }

      const prevRight = rightWing[r - 1]!;
      const currRight = rightWing[r]!;
      for (let i = 0; i < currRight.length; i += 1) {
        const target = currRight[i]!;
        const feeders = findArenaFeeders(prevRight, target, i);
        for (const feeder of feeders) {
          const x0 = feeder.box.x;
          const y0 = feeder.box.centerY;
          const x1 = target.box.x + target.box.width;
          const y1 = target.box.centerY;
          const midX = (x0 + x1) / 2;
          elbows.push({
            fromMatchId: feeder.box.matchId,
            toMatchId: target.box.matchId,
            side: "right",
            x0,
            y0,
            x1,
            y1,
            midX,
            path: elbowPath(x0, y0, midX, y1, x1),
          });
        }
      }
    }

    const leftSemis = leftWing[roundCount - 2] ?? [];
    const rightSemis = rightWing[roundCount - 2] ?? [];
    for (let i = 0; i < centerCards.length; i += 1) {
      const target = centerCards[i]!;
      for (const feeder of findCenterWingFeeders(leftSemis, target, i)) {
        const x0 = feeder.box.x + feeder.box.width;
        const y0 = feeder.box.centerY;
        const x1 = target.box.x;
        const y1 = target.box.centerY;
        const midX = (x0 + x1) / 2;
        elbows.push({
          fromMatchId: feeder.box.matchId,
          toMatchId: target.box.matchId,
          side: "center",
          x0,
          y0,
          x1,
          y1,
          midX,
          path: elbowPath(x0, y0, midX, y1, x1),
        });
      }
      for (const feeder of findCenterWingFeeders(rightSemis, target, i)) {
        const x0 = feeder.box.x;
        const y0 = feeder.box.centerY;
        const x1 = target.box.x + target.box.width;
        const y1 = target.box.centerY;
        const midX = (x0 + x1) / 2;
        elbows.push({
          fromMatchId: feeder.box.matchId,
          toMatchId: target.box.matchId,
          side: "center",
          x0,
          y0,
          x1,
          y1,
          midX,
          path: elbowPath(x0, y0, midX, y1, x1),
        });
      }
    }
  }

  // Serpentine seed chips & orthogonal lanes on outer edges of Block A and Block B.
  const seedLanes: ArenaSeedLane[] = [];
  if (includeSeedLanes) {
    if (roundCount === 1 && primaryFinal) {
      // 2-player Grand Final: #1 on the left feeding right, #2 on the right feeding left.
      const order = bracketSeedOrder(2);
      const header = MATCH_HEADER_HEIGHTS[primaryFinal.box.tier];
      const seatHeight = MATCH_SEAT_HEIGHTS[primaryFinal.box.tier];
      for (let slotValue = 0; slotValue < 2; slotValue += 1) {
        const slot = slotValue as 0 | 1;
        const seed = order[slot] ?? slot + 1;
        const isLeft = slot === 0;
        const targetSeatY =
          primaryFinal.box.y + header + slot * seatHeight + seatHeight / 2;
        const centerY =
          options.seedLaneSpread !== undefined
            ? primaryFinal.box.centerY +
              (slot === 0 ? -options.seedLaneSpread / 2 : options.seedLaneSpread / 2)
            : targetSeatY;
        const x = isLeft ? 0 : primaryFinal.box.x + primaryFinal.box.width + columnGap;
        const y = centerY - chipHeight / 2;
        const x0 = isLeft ? x + chipWidth : x;
        const x1 = isLeft
          ? primaryFinal.box.x
          : primaryFinal.box.x + primaryFinal.box.width;
        const midX = (x0 + x1) / 2;
        seedLanes.push({
          seed,
          order: slot,
          label: `#${seed}`,
          targetMatchId: primaryFinal.box.matchId,
          targetSlot: slot,
          side: isLeft ? "left" : "right",
          x,
          y,
          width: chipWidth,
          height: chipHeight,
          centerX: x + chipWidth / 2,
          centerY,
          path: elbowPath(x0, centerY, midX, targetSeatY, x1),
        });
      }
    } else if (roundCount >= 2) {
      const openingCards = [...(leftWing[0] ?? []), ...(rightWing[0] ?? [])];
      const fieldSize = openingCards.length * 2;
      const order = bracketSeedOrder(fieldSize);
      for (let cardIndex = 0; cardIndex < openingCards.length; cardIndex += 1) {
        const card = openingCards[cardIndex]!;
        const isLeft = card.box.side === "left";
        const header = MATCH_HEADER_HEIGHTS[card.box.tier];
        const seatHeight = MATCH_SEAT_HEIGHTS[card.box.tier];
        for (let slotValue = 0; slotValue < 2; slotValue += 1) {
          const slot = slotValue as 0 | 1;
          const laneOrder = cardIndex * 2 + slot;
          const seed = order[laneOrder];
          if (seed === undefined) continue;
          const targetSeatY = card.box.y + header + slot * seatHeight + seatHeight / 2;
          const centerY =
            options.seedLaneSpread !== undefined
              ? card.box.centerY +
                (slot === 0 ? -options.seedLaneSpread / 2 : options.seedLaneSpread / 2)
              : targetSeatY;
          const x = isLeft ? 0 : card.box.x + card.box.width + columnGap;
          const y = centerY - chipHeight / 2;
          const x0 = isLeft ? x + chipWidth : x;
          const x1 = isLeft ? card.box.x : card.box.x + card.box.width;
          const midX = (x0 + x1) / 2;
          seedLanes.push({
            seed,
            order: laneOrder,
            label: `#${seed}`,
            targetMatchId: card.box.matchId,
            targetSlot: slot,
            side: isLeft ? "left" : "right",
            x,
            y,
            width: chipWidth,
            height: chipHeight,
            centerX: x + chipWidth / 2,
            centerY,
            path: elbowPath(x0, centerY, midX, targetSeatY, x1),
          });
        }
      }
    }
  }

  const columns: ArenaBracketColumn[] = [
    ...leftColumns,
    ...(centerColumn ? [centerColumn] : []),
    ...[...rightColumnsByRound].reverse(),
  ];

  // Order cards consistently by roundIndex then matchIndex so lookups match RoundView order.
  const sortedCards = [...allWorking]
    .sort((a, b) => a.box.roundIndex - b.box.roundIndex || a.box.matchIndex - b.box.matchIndex)
    .map((entry) => entry.box);

  const totalWidth =
    sideMargin +
    columnCount * columnWidth +
    (columnCount - 1) * columnGap +
    sideMargin;

  let totalHeight = 0;
  for (const card of sortedCards) {
    totalHeight = Math.max(totalHeight, card.y + card.height);
  }
  for (const lane of seedLanes) {
    totalHeight = Math.max(totalHeight, lane.y + lane.height);
  }
  if (throne) {
    totalHeight = Math.max(totalHeight, throne.y + throne.height);
  }

  const layoutRev = [
    "ARENA",
    includeSeedLanes ? "SEEDS" : "NOSEEDS",
    ...ordered.map(
      (round) =>
        `${round.stage}:${round.matches.length}:${orderedMatches(round.matches)
          .map((match) => match.id)
          .join(",")}`,
    ),
  ].join("|");

  return {
    cards: sortedCards,
    elbows,
    seedLanes,
    columns,
    throne,
    width: totalWidth,
    height: totalHeight,
    layoutRev,
  };
}

