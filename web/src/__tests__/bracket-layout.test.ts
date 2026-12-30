import { describe, expect, it } from "vitest";
import {
  ARENA_COLUMN_GAP,
  ARENA_COLUMN_WIDTH,
  ARENA_MATCH_GAP,
  COLUMN_GAP,
  MATCH_CARD_HEIGHTS,
  MATCH_HEADER_HEIGHTS,
  MATCH_SEAT_HEIGHTS,
  ORTHOGONAL_PATH_PATTERN,
  ROUND_COLUMN_WIDTH,
  SEED_CHIP_HEIGHT,
  SEED_CHIP_WIDTH,
  bracketSeedOrder,
  computeArenaBracketLayout,
  computeBracketLayout,
  selectMatchTier,
} from "../layout/bracketLayout";
import {
  MATCH_STATUSES,
  type MatchStatus,
  type MatchView,
  type RoundStage,
  type RoundView,
} from "../contracts";

const PATH_GRAMMAR = /^M\s+-?[\d.]+\s+-?[\d.]+(\s+[HV]\s+-?[\d.]+)*$/;

function match(
  id: string,
  matchIndex: number,
  status: MatchStatus = "OPEN",
  nextMatchId: string | null = null,
  nextSlot: 0 | 1 | null = null,
): MatchView {
  return {
    id,
    round_id: `round-${id.split("-")[0]}`,
    round_number: 1,
    match_index: matchIndex,
    table_number: status === "BYE" || status === "SCHEDULED" ? null : matchIndex + 1,
    status,
    seats: [
      { slot: 0, participant_id: `${id}-a` },
      { slot: 1, participant_id: `${id}-b` },
    ],
    next_match_id: nextMatchId,
    next_slot: nextSlot,
    winner_id: null,
    resolved_by: null,
    completed_at: null,
    submission_count: 0,
    my_submission: null,
  };
}

function round(
  id: string,
  number: number,
  stage: RoundStage,
  matches: MatchView[],
): RoundView {
  return {
    id,
    number,
    stage,
    status: "ACTIVE",
    forced_rematch: false,
    created_at: 1,
    completed_at: null,
    matches,
  };
}

function singleElim8(status: MatchStatus = "OPEN"): RoundView[] {
  return [
    round("qf", 1, "ELIMINATION", [
      match("qf-0", 0, status, "sf-0", 0),
      match("qf-1", 1, status, "sf-0", 1),
      match("qf-2", 2, status, "sf-1", 0),
      match("qf-3", 3, status, "sf-1", 1),
    ]),
    round("sf", 2, "ELIMINATION", [
      match("sf-0", 0, status, "final-0", 0),
      match("sf-1", 1, status, "final-0", 1),
    ]),
    round("final", 3, "ELIMINATION", [match("final-0", 0, status)]),
  ];
}

function swissTopCut4(status: MatchStatus = "OPEN"): RoundView[] {
  return [
    round("swiss-1", 1, "SWISS", [
      match("sw1-0", 0, status),
      match("sw1-1", 1, status),
    ]),
    round("swiss-2", 2, "SWISS", [
      match("sw2-0", 0, status),
      match("sw2-1", 1, status),
    ]),
    round("topcut-semi", 3, "TOP_CUT", [
      match("tc-sf-0", 0, status, "tc-final-0", 0),
      match("tc-sf-1", 1, status, "tc-final-0", 1),
    ]),
    round("topcut-final", 4, "TOP_CUT", [match("tc-final-0", 0, status)]),
  ];
}

describe("bracket layout: fixed-height invariant", () => {
  it("selects the three fixed tiers from cards-per-column", () => {
    expect(selectMatchTier(0)).toBe("full");
    expect(selectMatchTier(3)).toBe("full");
    expect(selectMatchTier(4)).toBe("compact");
    expect(selectMatchTier(5)).toBe("compact");
    expect(selectMatchTier(6)).toBe("compact");
    expect(selectMatchTier(7)).toBe("mini");
    expect(MATCH_CARD_HEIGHTS).toEqual({ full: 188, compact: 158, mini: 128 });
    expect(MATCH_HEADER_HEIGHTS).toEqual({ full: 36, compact: 30, mini: 24 });
    expect(MATCH_SEAT_HEIGHTS).toEqual({ full: 48, compact: 42, mini: 34 });
  });

  it("gives every card in a column one exact outer height per tier", () => {
    const rounds: RoundView[] = [
      round("r-full", 1, "ELIMINATION", [0, 1, 2].map((i) => match(`full-${i}`, i))),
      round("r-compact", 2, "ELIMINATION", [0, 1, 2, 3, 4, 5].map((i) => match(`compact-${i}`, i))),
      round("r-mini", 3, "ELIMINATION", [0, 1, 2, 3, 4, 5, 6, 7].map((i) => match(`mini-${i}`, i))),
    ];
    const layout = computeBracketLayout("SINGLE_ELIMINATION", rounds);
    expect(layout.columns.map((column) => column.tier)).toEqual(["full", "compact", "mini"]);
    expect(layout.columns.map((column) => column.cardHeight)).toEqual([188, 158, 128]);

    for (const card of layout.cards) {
      const column = layout.columns.find((c) => c.roundIndex === card.roundIndex)!;
      expect(card.height).toBe(MATCH_CARD_HEIGHTS[column.tier]);
      expect(card.height).toBe(column.cardHeight);
      expect(card.width).toBe(ROUND_COLUMN_WIDTH);
    }
    for (const column of layout.columns) {
      const columnCards = layout.cards.filter((card) => card.roundIndex === column.roundIndex);
      expect(new Set(columnCards.map((card) => card.height)).size).toBe(1);
    }
  });

  it("never resizes or moves a card for any MatchStatus (all seven states)", () => {
    const baseline = computeBracketLayout("SINGLE_ELIMINATION", singleElim8("OPEN"));
    for (const status of MATCH_STATUSES) {
      const layout = computeBracketLayout("SINGLE_ELIMINATION", singleElim8(status));
      expect(layout.cards, status).toEqual(baseline.cards);
      expect(layout.elbows, status).toEqual(baseline.elbows);
      expect(layout.columns, status).toEqual(baseline.columns);
      expect(layout.layoutRev, status).toBe(baseline.layoutRev);
      for (const card of layout.cards) {
        expect([188, 158, 128], status).toContain(card.height);
      }
    }
  });

  it("keeps fixed heights and y positions for a single mixed-state column", () => {
    const mixed = MATCH_STATUSES.map((status, i) =>
      match(`mixed-${i}`, i, status),
    );
    const layout = computeBracketLayout("SWISS_TOP_CUT", [
      round("swiss", 1, "SWISS", mixed),
    ]);
    expect(layout.cards).toHaveLength(MATCH_STATUSES.length);
    const heights = new Set(layout.cards.map((card) => card.height));
    expect(heights.size).toBe(1);
    for (let i = 1; i < layout.cards.length; i += 1) {
      expect(layout.cards[i]!.y - layout.cards[i - 1]!.y).toBeCloseTo(layout.cards[i]!.height + 24, 5);
    }
  });
});

describe("bracket layout: orthogonal SVG grammar", () => {
  it("emits only M/H/V connectors for Single Elimination", () => {
    const layout = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    expect(layout.elbows).toHaveLength(6);
    for (const elbow of layout.elbows) {
      expect(elbow.path, elbow.path).toMatch(PATH_GRAMMAR);
      expect(elbow.path).not.toMatch(/[CQASTcqast]/);
      expect(elbow.path).not.toContain("L");
    }
  });

  it("emits only M/H/V connectors for Swiss -> Top-Cut seeding lanes", () => {
    const layout = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4());
    expect(layout.seedLanes).toHaveLength(4);
    for (const lane of layout.seedLanes) {
      expect(lane.path, lane.path).toMatch(PATH_GRAMMAR);
    }
    expect(layout.elbows.length).toBeGreaterThan(0);
    for (const elbow of layout.elbows) {
      expect(elbow.path, elbow.path).toMatch(PATH_GRAMMAR);
    }
  });
});

describe("bracket layout: Single Elimination binary tree", () => {
  it("centres each later card on the exact mean of its two feeder centres", () => {
    const layout = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    const byId = new Map(layout.cards.map((card) => [card.matchId, card]));
    const center = (id: string): number => byId.get(id)!.centerY;

    for (const roundIndex of [1, 2]) {
      const cards = layout.cards.filter((card) => card.roundIndex === roundIndex);
      for (const card of cards) {
        const feeders = layout.elbows
          .filter((elbow) => elbow.toMatchId === card.matchId)
          .map((elbow) => byId.get(elbow.fromMatchId)!);
        expect(feeders.length, card.matchId).toBe(2);
        const mean = (feeders[0]!.centerY + feeders[1]!.centerY) / 2;
        expect(card.centerY, card.matchId).toBeCloseTo(mean, 8);
      }
    }
    expect(center("sf-0")).toBeCloseTo((center("qf-0") + center("qf-1")) / 2, 8);
    expect(center("sf-1")).toBeCloseTo((center("qf-2") + center("qf-3")) / 2, 8);
    expect(center("final-0")).toBeCloseTo((center("sf-0") + center("sf-1")) / 2, 8);
  });

  it("anchors every elbow on the feeder right edge and the parent left edge", () => {
    const layout = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    const byId = new Map(layout.cards.map((card) => [card.matchId, card]));
    for (const elbow of layout.elbows) {
      const feeder = byId.get(elbow.fromMatchId)!;
      const parent = byId.get(elbow.toMatchId)!;
      expect(elbow.x0).toBe(feeder.x + feeder.width);
      expect(elbow.y0).toBe(feeder.centerY);
      expect(elbow.x1).toBe(parent.x);
      expect(elbow.y1).toBe(parent.centerY);
      const previousColumnX = layout.columns[feeder.roundIndex]!.x;
      expect(elbow.midX).toBe(previousColumnX + ROUND_COLUMN_WIDTH + COLUMN_GAP / 2);
      expect(elbow.path).toBe(
        `M ${elbow.x0} ${elbow.y0} H ${elbow.midX} V ${elbow.y1} H ${elbow.x1}`,
      );
    }
  });

  it("aligns later rounds structurally even without next_match_id links", () => {
    const rounds: RoundView[] = [
      round("r1", 1, "ELIMINATION", [0, 1, 2, 3].map((i) => match(`m1-${i}`, i))),
      round("r2", 2, "ELIMINATION", [0, 1].map((i) => match(`m2-${i}`, i))),
      round("r3", 3, "ELIMINATION", [match("m3-0", 0)]),
    ];
    const layout = computeBracketLayout("SINGLE_ELIMINATION", rounds);
    const byId = new Map(layout.cards.map((card) => [card.matchId, card]));
    expect(byId.get("m2-0")!.centerY).toBeCloseTo(
      (byId.get("m1-0")!.centerY + byId.get("m1-1")!.centerY) / 2,
      8,
    );
    expect(byId.get("m2-1")!.centerY).toBeCloseTo(
      (byId.get("m1-2")!.centerY + byId.get("m1-3")!.centerY) / 2,
      8,
    );
    expect(byId.get("m3-0")!.centerY).toBeCloseTo(
      (byId.get("m2-0")!.centerY + byId.get("m2-1")!.centerY) / 2,
      8,
    );
    expect(layout.elbows).toHaveLength(6);
  });

  it("uses leaf pitch (tier height + gap) for the first round", () => {
    const layout = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    const first = layout.cards.filter((card) => card.roundIndex === 0);
    expect(first).toHaveLength(4);
    for (let i = 1; i < first.length; i += 1) {
      expect(first[i]!.y - first[i - 1]!.y).toBeCloseTo(first[i]!.height + 24, 8);
    }
  });
});

describe("bracket layout: Swiss -> Top-Cut seeding lanes", () => {
  it("orders seeds with the C15 balanced serpentine bracket order", () => {
    expect(bracketSeedOrder(1)).toEqual([1]);
    expect(bracketSeedOrder(2)).toEqual([1, 2]);
    expect(bracketSeedOrder(4)).toEqual([1, 4, 2, 3]);
    expect(bracketSeedOrder(8)).toEqual([1, 8, 4, 5, 2, 7, 3, 6]);
    expect(bracketSeedOrder(16)).toEqual([
      1, 16, 8, 9, 4, 13, 5, 12, 2, 15, 7, 10, 3, 14, 6, 11,
    ]);
  });

  it("places seed chips #1..#N in tiebreaker order before the Top-Cut column", () => {
    const layout = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4());
    expect(layout.seedLanes.map((lane) => lane.label)).toEqual(["#1", "#4", "#2", "#3"]);
    expect(layout.seedLanes.map((lane) => lane.seed)).toEqual([1, 4, 2, 3]);
    expect(layout.seedLanes.map((lane) => lane.targetMatchId)).toEqual([
      "tc-sf-0",
      "tc-sf-0",
      "tc-sf-1",
      "tc-sf-1",
    ]);
    expect(layout.seedLanes.map((lane) => lane.targetSlot)).toEqual([0, 1, 0, 1]);
    for (const lane of layout.seedLanes) {
      expect(lane.width).toBe(SEED_CHIP_WIDTH);
      expect(lane.height).toBe(SEED_CHIP_HEIGHT);
    }
    const firstTopCutColumn = layout.columns.find((column) => column.stage === "TOP_CUT")!;
    const firstSwissColumn = layout.columns.find((column) => column.stage === "SWISS")!;
    expect(firstTopCutColumn.x).toBeGreaterThan(firstSwissColumn.x);
    expect(layout.seedLanes[0]!.x).toBeGreaterThan(firstSwissColumn.x + firstSwissColumn.width);
    expect(layout.seedLanes[0]!.x).toBeLessThan(firstTopCutColumn.x);
  });

  it("centres each Top-Cut card on the mean of its two lane feeders", () => {
    const layout = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4());
    const byId = new Map(layout.cards.map((card) => [card.matchId, card]));
    for (const matchId of ["tc-sf-0", "tc-sf-1"]) {
      const card = byId.get(matchId)!;
      const feeders = layout.seedLanes.filter((lane) => lane.targetMatchId === matchId);
      expect(feeders).toHaveLength(2);
      const mean = (feeders[0]!.centerY + feeders[1]!.centerY) / 2;
      expect(card.centerY, matchId).toBeCloseTo(mean, 8);
    }
    // The Top-Cut final still centres on its two semifinal feeders.
    const finalCard = byId.get("tc-final-0")!;
    expect(finalCard.centerY).toBeCloseTo(
      (byId.get("tc-sf-0")!.centerY + byId.get("tc-sf-1")!.centerY) / 2,
      8,
    );
  });

  it("routes lane elbows into the target Top-Cut seat centres", () => {
    const layout = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4());
    const byId = new Map(layout.cards.map((card) => [card.matchId, card]));
    for (const lane of layout.seedLanes) {
      const card = byId.get(lane.targetMatchId)!;
      const seatHeight = MATCH_SEAT_HEIGHTS[card.tier];
      const targetSeatY =
        card.y + MATCH_HEADER_HEIGHTS[card.tier] + lane.targetSlot * seatHeight + seatHeight / 2;
      expect(lane.path).toBe(
        `M ${lane.x + lane.width} ${lane.centerY} H ${lane.x + lane.width + COLUMN_GAP / 2} V ${targetSeatY} H ${card.x}`,
      );
    }
  });

  it("gives an 8-seed Top-Cut the C15 pair order 1v8, 4v5, 2v7, 3v6", () => {
    const rounds: RoundView[] = [
      round("swiss", 1, "SWISS", [0, 1, 2, 3].map((i) => match(`sw-${i}`, i))),
      round("topcut", 2, "TOP_CUT", [0, 1, 2, 3].map((i) => match(`tc-${i}`, i))),
    ];
    const layout = computeBracketLayout("SWISS_TOP_CUT", rounds);
    expect(layout.seedLanes.map((lane) => lane.label)).toEqual([
      "#1", "#8", "#4", "#5", "#2", "#7", "#3", "#6",
    ]);
  });

  it("draws no SWISS round connectors and stays independent of state", () => {
    const open = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4("OPEN"));
    const disputed = computeBracketLayout("SWISS_TOP_CUT", swissTopCut4("DISPUTED"));
    expect(disputed).toEqual(open);
    const swissIds = new Set(["sw1-0", "sw1-1", "sw2-0", "sw2-1"]);
    for (const elbow of open.elbows) {
      expect(swissIds.has(elbow.fromMatchId)).toBe(false);
      expect(swissIds.has(elbow.toMatchId)).toBe(false);
    }
  });
});

describe("bracket layout: determinism + structural revision", () => {
  it("is deterministic for the same structure", () => {
    const a = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    const b = computeBracketLayout("SINGLE_ELIMINATION", singleElim8());
    expect(a).toEqual(b);
    expect(a.layoutRev).toBe(b.layoutRev);
  });

  it("changes layoutRev only when the structure changes", () => {
    const base = computeBracketLayout("SINGLE_ELIMINATION", singleElim8("OPEN"));
    const stateOnly = computeBracketLayout("SINGLE_ELIMINATION", singleElim8("CONFIRMED"));
    expect(stateOnly.layoutRev).toBe(base.layoutRev);

    const structural = computeBracketLayout("SINGLE_ELIMINATION", [
      ...singleElim8(),
      round("extra", 4, "ELIMINATION", [match("extra-0", 0)]),
    ]);
    expect(structural.layoutRev).not.toBe(base.layoutRev);
  });

  it("handles a full round column of cards without overlap", () => {
    const layout = computeBracketLayout("SWISS_TOP_CUT", [
      round("swiss", 1, "SWISS", [0, 1, 2, 3, 4, 5, 6].map((i) => match(`m-${i}`, i))),
    ]);
    const cards = [...layout.cards].sort((a, b) => a.y - b.y);
    for (let i = 1; i < cards.length; i += 1) {
      expect(cards[i]!.y).toBeGreaterThanOrEqual(cards[i - 1]!.y + cards[i - 1]!.height + 24);
    }
    expect(layout.cards.every((card) => card.height === 128)).toBe(true);
  });
});

/* ------------------------------------------------------------------ */
/* Symmetrical NCAA / DBZ Tenkaichi Arena bracket layout              */
/* ------------------------------------------------------------------ */

const ARENA_FIELD_SIZES = [2, 4, 8, 16] as const;
const CURVE_OR_DIAGONAL_COMMANDS = /[LCAQSTlcaqst]/;

/** Complete linked elimination/top-cut tree: 2, 4, 8, or 16 players. */
function arenaTreeRounds(
  fieldSize: (typeof ARENA_FIELD_SIZES)[number],
  stage: "ELIMINATION" | "TOP_CUT" = "ELIMINATION",
  status: MatchStatus = "OPEN",
): RoundView[] {
  const totalRounds = Math.round(Math.log2(fieldSize));
  const prefix = stage === "TOP_CUT" ? "tc" : "el";
  return Array.from({ length: totalRounds }, (_, roundIndex) => {
    const matchCount = fieldSize / 2 ** (roundIndex + 1);
    const matches = Array.from({ length: matchCount }, (_, matchIndex) =>
      match(
        `${prefix}-r${roundIndex}-m${matchIndex}`,
        matchIndex,
        status,
        roundIndex < totalRounds - 1
          ? `${prefix}-r${roundIndex + 1}-m${Math.floor(matchIndex / 2)}`
          : null,
        roundIndex < totalRounds - 1 ? ((matchIndex % 2) as 0 | 1) : null,
      ),
    );
    return round(`${prefix}-r${roundIndex}`, roundIndex + 1, stage, matches);
  });
}

describe("bracket layout: symmetrical NCAA / DBZ Arena", () => {
  it("keeps Block A strictly left and Block B strictly right of the Center Grand Final for 2/4/8/16-player trees", () => {
    for (const fieldSize of ARENA_FIELD_SIZES) {
      const label = `${fieldSize}-player`;
      const rounds = arenaTreeRounds(fieldSize);
      const layout = computeArenaBracketLayout(rounds);
      const centerColumn = layout.columns.find((column) => column.side === "center");

      expect(centerColumn, label).toBeTruthy();
      expect(centerColumn!.blockLabel, label).toBe("GRAND FINAL");

      const centerCards = layout.cards.filter((card) => card.side === "center");
      const grandFinal = centerCards[0];
      expect(centerCards, label).toHaveLength(1);
      expect(grandFinal!.columnIndex, label).toBe(centerColumn!.columnIndex);
      expect(grandFinal!.roundIndex, label).toBe(rounds.length - 1);
      expect(grandFinal!.x, label).toBe(centerColumn!.x);
      expect(grandFinal!.width, label).toBe(ARENA_COLUMN_WIDTH);
      expect(layout.cards, label).toHaveLength(fieldSize - 1);

      const leftCards = layout.cards.filter((card) => card.side === "left");
      const rightCards = layout.cards.filter((card) => card.side === "right");
      expect(leftCards, label).toHaveLength(fieldSize / 2 - 1);
      expect(rightCards, label).toHaveLength(fieldSize / 2 - 1);
      for (const card of leftCards) {
        expect(
          card.x + card.width,
          `${label} ${card.matchId} sits left of the Grand Final`,
        ).toBeLessThan(grandFinal!.x);
      }
      for (const card of rightCards) {
        expect(card.x, `${label} ${card.matchId} sits right of the Grand Final`).toBeGreaterThan(
          grandFinal!.x + grandFinal!.width,
        );
      }

      // Left and right columns mirror one another around the Center Grand Final column.
      const leftColumns = layout.columns.filter((column) => column.side === "left");
      expect(leftColumns, label).toHaveLength(rounds.length - 1);
      for (const leftColumn of leftColumns) {
        const rightColumn = layout.columns.find(
          (column) => column.side === "right" && column.roundIndex === leftColumn.roundIndex,
        );
        expect(rightColumn, `${label} round ${leftColumn.roundIndex}`).toBeTruthy();
        expect(leftColumn.blockLabel, label).toBe("BLOCK A");
        expect(rightColumn!.blockLabel, label).toBe("BLOCK B");
        expect(leftColumn.x + rightColumn!.x, label).toBeCloseTo(centerColumn!.x * 2, 8);
      }

      // The Champion Crown / Throne anchors directly above the Grand Final.
      expect(layout.throne, label).toBeTruthy();
      expect(layout.throne!.finalMatchId, label).toBe(grandFinal!.matchId);
      expect(layout.throne!.centerX, label).toBeCloseTo(grandFinal!.centerX, 8);
      expect(layout.throne!.y + layout.throne!.height, label).toBeLessThan(grandFinal!.y);
      expect(layout.throne!.path, label).toMatch(ORTHOGONAL_PATH_PATTERN);

      // Opening-round wing cards keep the deterministic Arena leaf pitch.
      const openingLeft = leftCards
        .filter((card) => card.roundIndex === 0)
        .sort((a, b) => a.matchIndex - b.matchIndex);
      for (let i = 1; i < openingLeft.length; i += 1) {
        expect(openingLeft[i]!.y - openingLeft[i - 1]!.y, label).toBeCloseTo(
          openingLeft[i]!.height + ARENA_MATCH_GAP,
          8,
        );
      }
    }
  });

  it("emits only orthogonal M-H-V-H elbows and seed lanes for every field size", () => {
    for (const fieldSize of ARENA_FIELD_SIZES) {
      const layout = computeArenaBracketLayout(arenaTreeRounds(fieldSize), {
        includeSeedLanes: true,
      });
      const paths = [
        ...layout.elbows.map((elbow) => ({ kind: "elbow", path: elbow.path })),
        ...layout.seedLanes.map((lane) => ({ kind: "seed lane", path: lane.path })),
      ];
      expect(paths.length, `${fieldSize}-player`).toBeGreaterThan(0);
      if (fieldSize > 2) expect(layout.elbows.length, `${fieldSize}-player`).toBeGreaterThan(0);

      for (const { kind, path } of paths) {
        const context = `${fieldSize}-player ${kind}: ${path}`;
        expect(path, context).toMatch(ORTHOGONAL_PATH_PATTERN);
        expect(path, context).not.toMatch(CURVE_OR_DIAGONAL_COMMANDS);
        expect(path, context).toMatch(
          /^M\s+-?[\d.]+\s+-?[\d.]+(\s+H\s+-?[\d.]+\s+V\s+-?[\d.]+\s+H\s+-?[\d.]+)+$/,
        );
      }
      if (layout.throne) {
        expect(layout.throne.path).toMatch(ORTHOGONAL_PATH_PATTERN);
        expect(layout.throne.path).not.toMatch(CURVE_OR_DIAGONAL_COMMANDS);
      }
    }
  });

  it("has zero x/y/width/height drift across all seven MatchStatus values", () => {
    expect(MATCH_STATUSES).toHaveLength(7);
    for (const fieldSize of ARENA_FIELD_SIZES) {
      const baseline = computeArenaBracketLayout(
        arenaTreeRounds(fieldSize, "ELIMINATION", "OPEN"),
        { includeSeedLanes: true },
      );
      for (const status of MATCH_STATUSES) {
        const label = `${fieldSize}-player ${status}`;
        const layout = computeArenaBracketLayout(
          arenaTreeRounds(fieldSize, "ELIMINATION", status),
          { includeSeedLanes: true },
        );
        expect(layout, label).toEqual(baseline);
        expect(layout.layoutRev, label).toBe(baseline.layoutRev);

        layout.cards.forEach((card, index) => {
          const reference = baseline.cards[index]!;
          const context = `${label} ${card.matchId}`;
          expect(card.matchId, context).toBe(reference.matchId);
          expect(card.x - reference.x, `${context} x drift`).toBe(0);
          expect(card.y - reference.y, `${context} y drift`).toBe(0);
          expect(card.width - reference.width, `${context} width drift`).toBe(0);
          expect(card.height - reference.height, `${context} height drift`).toBe(0);
        });
        layout.seedLanes.forEach((lane, index) => {
          const reference = baseline.seedLanes[index]!;
          const context = `${label} seed ${lane.label}`;
          expect(lane.x - reference.x, `${context} x drift`).toBe(0);
          expect(lane.y - reference.y, `${context} y drift`).toBe(0);
          expect(lane.width - reference.width, `${context} width drift`).toBe(0);
          expect(lane.height - reference.height, `${context} height drift`).toBe(0);
        });
      }
    }
  });

  it("gives Top 4 #1/#4 on Block A and #2/#3 on Block B, and Top 8 #1/#8/#4/#5 left with #2/#7/#3/#6 right", () => {
    const top4 = computeArenaBracketLayout(arenaTreeRounds(4, "TOP_CUT"), {
      includeSeedLanes: true,
    });
    expect(top4.seedLanes.filter((lane) => lane.side === "left").map((lane) => lane.label)).toEqual([
      "#1",
      "#4",
    ]);
    expect(top4.seedLanes.filter((lane) => lane.side === "right").map((lane) => lane.label)).toEqual([
      "#2",
      "#3",
    ]);

    const top8 = computeArenaBracketLayout(arenaTreeRounds(8, "TOP_CUT"), {
      includeSeedLanes: true,
    });
    expect(top8.seedLanes.filter((lane) => lane.side === "left").map((lane) => lane.label)).toEqual([
      "#1",
      "#8",
      "#4",
      "#5",
    ]);
    expect(top8.seedLanes.filter((lane) => lane.side === "right").map((lane) => lane.label)).toEqual([
      "#2",
      "#7",
      "#3",
      "#6",
    ]);

    for (const layout of [top4, top8]) {
      for (const lane of layout.seedLanes) {
        const target = layout.cards.find((card) => card.matchId === lane.targetMatchId)!;
        expect(target, lane.label).toBeTruthy();
        if (lane.side === "left") {
          expect(lane.x, lane.label).toBe(0);
          expect(target.x - (lane.x + lane.width), lane.label).toBe(ARENA_COLUMN_GAP);
        } else {
          expect(lane.x - (target.x + target.width), lane.label).toBe(ARENA_COLUMN_GAP);
        }
      }
    }
  });

  it("defaults seed lanes on only for the single-round 2-player tree (#1 left, #2 right)", () => {
    const twoPlayer = computeArenaBracketLayout(arenaTreeRounds(2));
    expect(twoPlayer.cards).toHaveLength(1);
    expect(twoPlayer.cards[0]!.side).toBe("center");
    expect(twoPlayer.elbows).toHaveLength(0);
    expect(twoPlayer.seedLanes.map((lane) => [lane.side, lane.label])).toEqual([
      ["left", "#1"],
      ["right", "#2"],
    ]);
    expect(twoPlayer.throne?.finalMatchId).toBe(twoPlayer.cards[0]!.matchId);

    const fourPlayerDefault = computeArenaBracketLayout(arenaTreeRounds(4));
    expect(fourPlayerDefault.seedLanes).toHaveLength(0);
    const fourPlayerSeeded = computeArenaBracketLayout(arenaTreeRounds(4), {
      includeSeedLanes: true,
    });
    expect(fourPlayerSeeded.seedLanes).toHaveLength(4);
  });
});
