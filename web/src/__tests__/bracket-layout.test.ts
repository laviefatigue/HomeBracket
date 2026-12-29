import { describe, expect, it } from "vitest";
import {
  COLUMN_GAP,
  MATCH_CARD_HEIGHTS,
  MATCH_HEADER_HEIGHTS,
  MATCH_SEAT_HEIGHTS,
  ROUND_COLUMN_WIDTH,
  SEED_CHIP_HEIGHT,
  SEED_CHIP_WIDTH,
  bracketSeedOrder,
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
