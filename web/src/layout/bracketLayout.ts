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
