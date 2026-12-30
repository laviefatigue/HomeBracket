import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { BracketStage } from "../surfaces/BracketStage";
import { ORTHOGONAL_PATH_PATTERN } from "../layout/bracketLayout";
import {
  MATCH_STATUSES,
  type MatchStatus,
  type MatchView,
  type ParticipantView,
  type RoundStage,
  type RoundStatus,
  type RoundView,
  type StandingRow,
  type TournamentSnapshot,
  type TournamentView,
} from "../contracts";

/* ------------------------------------------------------------------ */
/* api is mocked: stage tests run in preview mode (zero network) and   */
/* the TV test drives the mocked SSE subscription by hand.             */
/* ------------------------------------------------------------------ */

const tvMock = vi.hoisted(() => ({
  envelope: { current: null as unknown },
  closeCount: { current: 0 },
  handlers: {
    current: null as null | {
      onSnapshot?: (envelope: unknown) => void;
      onTvPinned?: (event: unknown) => void;
      onStateChange?: (state: "live" | "reconnecting" | "offline") => void;
    },
  },
}));

vi.mock("../api", () => ({
  getSnapshot: () => Promise.reject(new Error("network disabled in tests")),
  getTvSnapshot: () => Promise.resolve(tvMock.envelope.current),
  subscribeTournament: () => ({ state: "live", close: () => {} }),
  subscribeTv: (
    handlers: NonNullable<typeof tvMock.handlers.current>,
  ) => {
    tvMock.handlers.current = handlers;
    handlers.onStateChange?.("live");
    return {
      state: "live" as const,
      close: () => {
        tvMock.closeCount.current += 1;
      },
    };
  },
}));

/* ------------------------------------------------------------------ */
/* DTO-shaped fixtures (same shape as the Storybook fixtures)          */
/* ------------------------------------------------------------------ */

const NAMES = ["Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June", "Pax"];

function pid(seed: number): string {
  return "p-" + seed;
}

function participant(seed: number): ParticipantView {
  return {
    id: pid(seed),
    display_name: NAMES[seed - 1] ?? "Player " + seed,
    seed,
    status: "ACTIVE",
    entry_round: 1,
    joined_at: 0,
    dropped_at: null,
  };
}

function fixtureMatch(
  id: string,
  status: MatchStatus,
  matchIndex: number,
  seats: number[],
): MatchView {
  return {
    id,
    round_id: "round-1",
    round_number: 1,
    match_index: matchIndex,
    table_number: status === "BYE" ? null : matchIndex + 1,
    status,
    seats: seats.map((seed, slot) => ({ slot: slot as 0 | 1, participant_id: pid(seed) })),
    next_match_id: null,
    next_slot: null,
    winner_id: status === "CONFIRMED" || status === "BYE" ? pid(seats[0]) : null,
    resolved_by: status === "CONFIRMED" ? "DUAL_CONFIRM" : status === "BYE" ? "BYE" : null,
    completed_at: null,
    submission_count:
      status === "CONFIRMED" ? 2 : status === "PENDING_CONFIRM" ? 1 : status === "DISPUTED" ? 2 : 0,
    my_submission: null,
  };
}

function fixtureRound(
  id: string,
  number: number,
  stage: RoundStage,
  status: RoundStatus,
  matches: MatchView[],
): RoundView {
  return {
    id,
    number,
    stage,
    status,
    forced_rematch: false,
    created_at: 0,
    completed_at: null,
    matches,
  };
}

function fixtureStandings(count: number): StandingRow[] {
  return Array.from({ length: count }, (_, index) => ({
    rank: index + 1,
    participant_id: pid(index + 1),
    display_name: NAMES[index] ?? "Player " + (index + 1),
    seed: index + 1,
    status: "ACTIVE",
    match_points: count - index,
    wins: count - index,
    losses: index,
    byes: 0,
    omw_pct: Math.max(1 / 3, 0.5 - index * 0.02),
    oomw_pct: Math.max(1 / 3, 0.5 - index * 0.01),
  }));
}

function fixtureSnapshot(config: {
  id?: string;
  name?: string;
  format?: TournamentSnapshot["tournament"]["format"];
  state?: TournamentSnapshot["tournament"]["state"];
  currentRound?: number;
  rounds: RoundView[];
  standings?: StandingRow[];
}): TournamentSnapshot {
  const tournament: TournamentView = {
    id: config.id ?? "t-stage",
    name: config.name ?? "Tuesday Smash",
    series_tag: "TUESDAY",
    format: config.format ?? "SWISS_TOP_CUT",
    state: config.state ?? "IN_PROGRESS",
    registration_open: false,
    round_count: 5,
    top_cut_size: 4,
    current_round: config.currentRound ?? 1,
    max_participants: 8,
    revision: 7,
    created_at: 0,
    started_at: 1,
    completed_at: config.state === "COMPLETED" ? 2 : null,
    credential_purged_at: null,
  };
  return {
    tournament,
    participants: NAMES.map((_, index) => participant(index + 1)),
    rounds: config.rounds,
    standings: config.standings ?? fixtureStandings(8),
    server_time: 3,
  };
}

function swissLiveFixture(name = "Tuesday Smash"): TournamentSnapshot {
  return fixtureSnapshot({
    name,
    currentRound: 2,
    rounds: [
      fixtureRound("r1", 1, "SWISS", "COMPLETED", [
        fixtureMatch("r1-m0", "CONFIRMED", 0, [1, 5]),
        fixtureMatch("r1-m1", "CONFIRMED", 1, [2, 6]),
        fixtureMatch("r1-m2", "CONFIRMED", 2, [3, 7]),
        fixtureMatch("r1-m3", "CONFIRMED", 3, [4, 8]),
      ]),
      fixtureRound("r2", 2, "SWISS", "ACTIVE", [
        fixtureMatch("r2-m0", "CONFIRMED", 0, [1, 6]),
        fixtureMatch("r2-m1", "PENDING_CONFIRM", 1, [3, 8]),
        fixtureMatch("r2-m2", "OPEN", 2, [2, 5]),
        fixtureMatch("r2-m3", "OPEN", 3, [4, 7]),
      ]),
    ],
  });
}

function singleElimFixture(state: TournamentSnapshot["tournament"]["state"] = "IN_PROGRESS"): TournamentSnapshot {
  return fixtureSnapshot({
    id: "t-single-elim",
    name: "Friday Knockout",
    format: "SINGLE_ELIMINATION",
    state,
    rounds: [
      fixtureRound("qf", 1, "ELIMINATION", state === "COMPLETED" ? "COMPLETED" : "ACTIVE", [
        { ...fixtureMatch("qf-0", "CONFIRMED", 0, [1, 8]), next_match_id: "sf-0", next_slot: 0 },
        { ...fixtureMatch("qf-1", "CONFIRMED", 1, [4, 5]), next_match_id: "sf-0", next_slot: 1 },
        { ...fixtureMatch("qf-2", "CONFIRMED", 2, [2, 7]), next_match_id: "sf-1", next_slot: 0 },
        { ...fixtureMatch("qf-3", "CONFIRMED", 3, [3, 6]), next_match_id: "sf-1", next_slot: 1 },
      ]),
      fixtureRound("sf", 2, "ELIMINATION", "SCHEDULED", [
        { ...fixtureMatch("sf-0", "CONFIRMED", 0, [1, 4]), next_match_id: "final-0", next_slot: 0 },
        { ...fixtureMatch("sf-1", "CONFIRMED", 1, [2, 3]), next_match_id: "final-0", next_slot: 1 },
      ]),
      fixtureRound("final", 3, "ELIMINATION", state === "COMPLETED" ? "COMPLETED" : "SCHEDULED", [
        fixtureMatch("final-0", state === "COMPLETED" ? "CONFIRMED" : "SCHEDULED", 0, state === "COMPLETED" ? [1, 2] : []),
      ]),
    ],
  });
}

function swissTopCutFixture(): TournamentSnapshot {
  return fixtureSnapshot({
    id: "t-topcut",
    name: "Top Cut Night",
    rounds: [
      fixtureRound("swiss", 1, "SWISS", "COMPLETED", [
        fixtureMatch("sw-0", "CONFIRMED", 0, [1, 5]),
        fixtureMatch("sw-1", "CONFIRMED", 1, [2, 6]),
        fixtureMatch("sw-2", "CONFIRMED", 2, [3, 7]),
        fixtureMatch("sw-3", "CONFIRMED", 3, [4, 8]),
      ]),
      fixtureRound("topcut-semi", 2, "TOP_CUT", "ACTIVE", [
        { ...fixtureMatch("tc-sf-0", "OPEN", 0, [1, 4]), next_match_id: "tc-final-0", next_slot: 0 },
        { ...fixtureMatch("tc-sf-1", "OPEN", 1, [2, 3]), next_match_id: "tc-final-0", next_slot: 1 },
      ]),
      fixtureRound("topcut-final", 3, "TOP_CUT", "SCHEDULED", [
        fixtureMatch("tc-final-0", "SCHEDULED", 0, []),
      ]),
    ],
  });
}

function mixedStatusFixture(statuses: readonly MatchStatus[]): TournamentSnapshot {
  const seatsByStatus = (status: MatchStatus, index: number): number[] => {
    if (status === "BYE") return [(index % 8) + 1];
    const left = ((index * 2) % 8) + 1;
    const right = ((index * 2 + 1) % 8) + 1;
    return left === right ? [left, (left % 8) + 1] : [left, right];
  };
  return fixtureSnapshot({
    id: "t-mixed",
    name: "Proof Night",
    rounds: [
      fixtureRound(
        "mixed",
        1,
        "SWISS",
        "ACTIVE",
        statuses.map((status, index) =>
          fixtureMatch("mx-" + index, status, index, seatsByStatus(status, index)),
        ),
      ),
    ],
    standings: fixtureStandings(8),
  });
}

function swissRoundOneProjectionFixture(): TournamentSnapshot {
  return fixtureSnapshot({
    id: "t-topcut-projected",
    name: "Swiss R1 Projection",
    currentRound: 1,
    rounds: [
      fixtureRound("r1", 1, "SWISS", "ACTIVE", [
        fixtureMatch("r1-m0", "OPEN", 0, [1, 5]),
        fixtureMatch("r1-m1", "OPEN", 1, [2, 6]),
        fixtureMatch("r1-m2", "OPEN", 2, [3, 7]),
        fixtureMatch("r1-m3", "OPEN", 3, [4, 8]),
      ]),
    ],
    // Rank order intentionally differs from participant seed order so the
    // projection provably uses live standings ranks, not the original seeds.
    standings: fixtureStandings(8).map((row, index) => {
      const sourceSeed = ((index + 4) % 8) + 1; // rank 1 -> p-5 (Ada), rank 4 -> p-8 (Pax)
      return {
        ...row,
        participant_id: pid(sourceSeed),
        display_name: NAMES[sourceSeed - 1] ?? row.display_name,
        seed: sourceSeed,
      };
    }),
  });
}

function connectorHighlightFixture(config: {
  qfStatuses: [MatchStatus, MatchStatus, MatchStatus, MatchStatus];
  overrideQf2?: boolean;
}): TournamentSnapshot {
  const qf = (
    id: string,
    index: number,
    nextMatchId: string,
    nextSlot: 0 | 1,
  ): MatchView => {
    const status = config.qfStatuses[index]!;
    const matchView = fixtureMatch(id, status, index, [index * 2 + 1, index * 2 + 2]);
    return {
      ...matchView,
      next_match_id: nextMatchId,
      next_slot: nextSlot,
      // A non-CONFIRMED match resolved by the organizer must still advance.
      ...(index === 2 && config.overrideQf2
        ? { resolved_by: "ADMIN_OVERRIDE" as const }
        : {}),
    };
  };
  return fixtureSnapshot({
    id: "t-connector-highlight",
    name: "Highlight Night",
    format: "SINGLE_ELIMINATION",
    rounds: [
      fixtureRound("qf", 1, "ELIMINATION", "ACTIVE", [
        qf("qf-0", 0, "sf-0", 0),
        qf("qf-1", 1, "sf-0", 1),
        qf("qf-2", 2, "sf-1", 0),
        qf("qf-3", 3, "sf-1", 1),
      ]),
      fixtureRound("sf", 2, "ELIMINATION", "ACTIVE", [
        { ...fixtureMatch("sf-0", "OPEN", 0, [1, 4]), next_match_id: "final-0", next_slot: 0 },
        { ...fixtureMatch("sf-1", "OPEN", 1, [2, 3]), next_match_id: "final-0", next_slot: 1 },
      ]),
      fixtureRound("final", 3, "ELIMINATION", "SCHEDULED", [
        fixtureMatch("final-0", "SCHEDULED", 0, []),
      ]),
    ],
  });
}

function envelope(snapshot: TournamentSnapshot) {
  return { tournament_id: snapshot.tournament.id, revision: snapshot.tournament.revision, snapshot, me: null };
}

function backplateOf(container: HTMLElement): string | null {
  const node = container.querySelector("[data-backplate]");
  return node ? node.getAttribute("data-backplate") : null;
}

beforeEach(() => {
  tvMock.envelope.current = null;
  tvMock.closeCount.current = 0;
  tvMock.handlers.current = null;
});

afterEach(() => {
  cleanup();
});

/* ------------------------------------------------------------------ */

describe("bracket stage: full-bleed stage", () => {
  it("renders zero docked sidecars and a closed standings drawer", () => {
    const view = render(<BracketStage tournamentId="t-stage" previewSnapshot={swissLiveFixture()} />);
    expect(view.container.querySelector(".bracket-stage")).toBeTruthy();
    expect(view.container.querySelector(".stage-scroll")).toBeTruthy();
    for (const banned of [
      ".ops-drawer",
      ".admin-ops-drawer",
      ".admin-ops-bar",
      ".qr-plate",
      ".qr-sheet",
      ".side-drawer",
      ".standings-drawer",
      ".drawer-scrim",
    ]) {
      expect(view.container.querySelector(banned), banned).toBeNull();
    }
    // Masthead carries the compact control set only.
    expect(screen.getByRole("button", { name: "Standings" })).toBeTruthy();
    expect(screen.getByLabelText("Backplate")).toBeTruthy();
    const masthead = view.container.querySelector(".masthead") as HTMLElement;
    expect(masthead.textContent).toContain("SWISS + TOP CUT \u00b7 R2/5");
    const connPill = masthead.querySelector("[data-conn-state]") as HTMLElement;
    expect(connPill.getAttribute("data-conn-state")).toBe("live");
    expect(connPill.textContent).toBe("LIVE");
  });
});

describe("bracket stage: standings drawer", () => {
  it("is closed by default, opens on the toggle, and closes on button and Escape", () => {
    const view = render(<BracketStage tournamentId="t-stage" previewSnapshot={swissLiveFixture()} />);
    expect(screen.queryByRole("dialog", { name: "Standings" })).toBeNull();

    const toggle = screen.getByRole("button", { name: "Standings" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);

    const dialog = screen.getByRole("dialog", { name: "Standings" });
    expect(dialog.classList.contains("standings-drawer")).toBe(true);
    const headers = ["Rank", "Player", "W\u2013L", "Pts", "OMW%", "OOMW%"];
    for (const header of headers) {
      expect(within(dialog).getByRole("columnheader", { name: header })).toBeTruthy();
    }
    const numericCells = dialog.querySelectorAll("td.mono");
    expect(numericCells.length).toBeGreaterThan(0);

    const closeButton = within(dialog).getByRole("button", { name: "Close standings" });
    expect(closeButton.classList.contains("btn")).toBe(true); // >=44px .btn target
    fireEvent.click(closeButton);
    expect(screen.queryByRole("dialog", { name: "Standings" })).toBeNull();
    expect(document.activeElement).toBe(toggle);

    fireEvent.click(toggle);
    expect(screen.getByRole("dialog", { name: "Standings" })).toBeTruthy();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Standings" })).toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
  });
});

describe("bracket stage: fixed-height match cards", () => {
  it("gives every MatchStatus the identical outer height, strip and tableau rotation", () => {
    const statuses: MatchStatus[] = [...MATCH_STATUSES]; // 7 states -> mini tier
    const view = render(<BracketStage previewSnapshot={mixedStatusFixture(statuses)} />);
    const cards = view.container.querySelectorAll<HTMLElement>("article.match-card");
    expect(cards).toHaveLength(statuses.length);

    // One column of 7 -> mini tier -> every card exactly 128px, 0px drift.
    for (const card of cards) {
      expect(card.style.height).toBe("128px");
      expect(card.dataset.tier).toBe("mini");
      expect(card.className).toContain("match-card--mini");
      expect(card.querySelector(".match-card__strip")).toBeTruthy();
      expect(card.querySelector(".match-card__header")).toBeTruthy();
    }
    const statusSet = new Set(Array.from(cards, (card) => card.dataset.status));
    expect(statusSet).toEqual(new Set(statuses));
    expect(new Set(Array.from(cards, (card) => card.style.height)).size).toBe(1);

    // Reserved status strip repaints per state without resizing.
    const strips = view.container.querySelectorAll<HTMLElement>(".match-card__strip");
    expect(strips).toHaveLength(statuses.length);
    expect(new Set(Array.from(strips, (strip) => strip.dataset.state))).toEqual(new Set(statuses));

    // Art-bible table rotation: 1 gold, 2 cyan, 3 pink, 4 purple, cycled.
    const tableaus = Array.from(cards, (card) => card.dataset.tableau);
    // BYE carries no table number -> neutral gold header; tables 1..5,7 prove cycling.
    expect(tableaus).toEqual(["gold", "cyan", "pink", "purple", "gold", "gold", "pink"]);

    // Status specifics: 1/2 badge, pink mismatch alert, green WIN!, gold BYE.
    const pending = view.container.querySelector('article[data-status="PENDING_CONFIRM"]');
    expect(pending?.textContent).toContain("1/2 CONFIRMED");
    const disputed = view.container.querySelector('article[data-status="DISPUTED"]');
    expect(disputed?.querySelector('[role="alert"]')?.textContent).toBe("MISMATCH");
    const confirmed = view.container.querySelector('article[data-status="CONFIRMED"]');
    expect(confirmed?.querySelector(".win-stamp--win")?.textContent).toBe("WIN!");
    const bye = view.container.querySelector('article[data-status="BYE"]');
    expect(bye?.querySelector(".pill--gold")?.textContent).toBe("BYE");
    expect(bye?.querySelector(".match-card__seat.is-bye")).toBeTruthy();
  });

  it("keeps the unpaired TBD slot at the same fixed height with the dashed class", () => {
    const view = render(
      <BracketStage
        previewSnapshot={fixtureSnapshot({
          name: "Proof Night",
          rounds: [
            fixtureRound("mixed", 1, "SWISS", "ACTIVE", [
              fixtureMatch("mx-0", "SCHEDULED", 0, []),
              fixtureMatch("mx-1", "OPEN", 1, [3, 4]),
            ]),
          ],
        })}
      />,
    );
    const tbd = view.container.querySelector("article.match-card--tbd") as HTMLElement;
    expect(tbd).toBeTruthy();
    expect(tbd.dataset.status).toBe("SCHEDULED");
    expect(tbd.style.height).toBe("188px"); // full tier, same as its OPEN sibling
    const open = view.container.querySelector('article[data-status="OPEN"]') as HTMLElement;
    expect(open.style.height).toBe(tbd.style.height);
    expect(tbd.textContent).toContain("WAITING");
  });
});

describe("bracket stage: details popover", () => {
  it("opens an absolute popover on click and never changes card heights", () => {
    const view = render(<BracketStage previewSnapshot={mixedStatusFixture(MATCH_STATUSES)} />);
    const cardHeights = () =>
      Array.from(view.container.querySelectorAll<HTMLElement>("article.match-card")).map(
        (card) => card.style.height,
      );
    const before = cardHeights();

    const disputed = view.container.querySelector('article[data-status="DISPUTED"]') as HTMLElement;
    const toggle = within(disputed).getByRole("button", { name: /match details/i });
    fireEvent.click(toggle);

    const popover = view.getByRole("dialog", { name: /match details/i });
    expect(popover.classList.contains("match-card__popover")).toBe(true);
    expect(popover.textContent).toContain("DISPUTED");

    expect(cardHeights()).toEqual(before); // zero flow impact

    fireEvent.keyDown(document, { key: "Escape" });
    expect(view.queryByRole("dialog", { name: /match details/i })).toBeNull();
    expect(cardHeights()).toEqual(before);
  });

  it("opens the DISPUTED popover from initialOpenMatchId with zero card drift", () => {
    const view = render(
      <BracketStage
        previewSnapshot={mixedStatusFixture(MATCH_STATUSES)}
        initialOpenMatchId="mx-3"
      />,
    );
    const cards = Array.from(view.container.querySelectorAll<HTMLElement>("article.match-card"));
    const before = cards.map((card) => card.style.height);
    expect(before.every((height) => height === "128px")).toBe(true);

    const popover = view.getByRole("dialog", { name: /match details/i });
    expect(popover.textContent).toContain("DISPUTED");
    expect(view.container.querySelector('article[data-status="DISPUTED"]')?.contains(popover)).toBe(
      true,
    );
    expect(cards.map((card) => card.style.height)).toEqual(before);
  });
});

describe("bracket stage: orthogonal SVG connectors", () => {
  it("renders only M-H-V-H elbows for the single elimination tree", () => {
    const view = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture()} />,
    );
    const paths = view.container.querySelectorAll<SVGPathElement>(".bracket-connectors path");
    expect(paths).toHaveLength(6); // 4 QF feeders + 2 SF feeders
    for (const path of paths) {
      const d = path.getAttribute("d") ?? "";
      expect(d).toMatch(ORTHOGONAL_PATH_PATTERN);
      expect(d).not.toMatch(/[LCAQSTlcaqst]/); // zero diagonals, zero curves
      expect(d.startsWith("M ")).toBe(true);
    }
  });

  it("renders seed lanes and orthogonal lane elbows for Swiss -> Top-Cut", () => {
    const view = render(
      <BracketStage tournamentId="t-topcut" previewSnapshot={swissTopCutFixture()} />,
    );
    const chips = view.container.querySelectorAll<HTMLElement>(".seed-chip");
    expect(Array.from(chips, (chip) => chip.textContent)).toEqual(["#1", "#4", "#2", "#3"]);
    expect(chips[0]?.dataset.seed).toBe("1");

    const paths = view.container.querySelectorAll<SVGPathElement>(".bracket-connectors path");
    // 2 semifinal->final elbows + 4 seed-lane elbows.
    expect(paths.length).toBe(6);
    for (const path of paths) {
      expect(path.getAttribute("d") ?? "").toMatch(ORTHOGONAL_PATH_PATTERN);
    }
    const canvas = view.container.querySelector(".bracket-canvas");
    expect(canvas?.getAttribute("data-layout-rev")).toBeTruthy();
  });
});

describe("bracket stage: in-memory backplate", () => {
  let storageSpies: Array<ReturnType<typeof vi.spyOn>> = [];

  beforeEach(() => {
    storageSpies = [
      vi.spyOn(Storage.prototype, "getItem"),
      vi.spyOn(Storage.prototype, "setItem"),
      vi.spyOn(Storage.prototype, "removeItem"),
      vi.spyOn(Storage.prototype, "clear"),
    ];
  });

  afterEach(() => {
    for (const spy of storageSpies) spy.mockRestore();
  });

  it("cycles with ] and [ outside inputs, wraps, and switches via the selector with zero storage calls", () => {
    const view = render(<BracketStage tournamentId="t-stage" previewSnapshot={swissLiveFixture()} />);
    expect(backplateOf(view.container)).toBe("01-studio-paper");

    const root = view.getByRole("region", { name: "Bracket stage" });
    fireEvent.keyDown(root, { key: "]" });
    expect(backplateOf(view.container)).toBe("02-spiderverse-tavern");
    fireEvent.keyDown(root, { key: "]" });
    expect(backplateOf(view.container)).toBe("03-comic-splash");
    fireEvent.keyDown(root, { key: "]" });
    expect(backplateOf(view.container)).toBe("01-studio-paper"); // wraps
    fireEvent.keyDown(root, { key: "[" });
    expect(backplateOf(view.container)).toBe("03-comic-splash");

    fireEvent.change(screen.getByLabelText("Backplate"), {
      target: { value: "02-spiderverse-tavern" },
    });
    expect(backplateOf(view.container)).toBe("02-spiderverse-tavern");

    // Keys typed into inputs never cycle the plate.
    const select = screen.getByLabelText("Backplate") as HTMLSelectElement;
    fireEvent.keyDown(select, { key: "]" });
    expect(backplateOf(view.container)).toBe("02-spiderverse-tavern");

    for (const spy of storageSpies) expect(spy).not.toHaveBeenCalled();
  });

  it("defaults tv to spiderverse tavern and flips to comic splash when completed", () => {
    const live = render(<BracketStage mode="tv" previewSnapshot={swissLiveFixture("Live Event")} />);
    expect(backplateOf(live.container)).toBe("02-spiderverse-tavern");
    live.unmount();

    const done = render(
      <BracketStage mode="tv" previewSnapshot={singleElimFixture("COMPLETED")} />,
    );
    expect(backplateOf(done.container)).toBe("03-comic-splash");
    done.unmount();

    const stageCompleted = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture("COMPLETED")} />,
    );
    expect(backplateOf(stageCompleted.container)).toBe("01-studio-paper"); // stage keeps paper
  });
});

describe("bracket stage: champion moment and live TV switch", () => {
  it("shows a dashed TBD champion slot on a live single-elim stage (no TV pill, brand kept)", () => {
    const view = render(<BracketStage previewSnapshot={singleElimFixture()} />);
    const plaque = view.container.querySelector(".champion-plaque--tbd") as HTMLElement;
    expect(plaque).toBeTruthy();
    expect(plaque.textContent).toContain("TBD CHAMPION");
    expect(view.container.querySelector(".pill--tv")).toBeNull();
    expect(view.container.querySelector(".brand-mark")?.textContent).toContain("HOMEBRACKET");
    expect(view.container.querySelector("main.bracket-stage__main")).toBeTruthy();
  });

  it("shows the champion banner and auto-opens the drawer once when COMPLETED", () => {
    const view = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture("COMPLETED")} />,
    );
    const plaque = view.container.querySelector(".champion-plaque") as HTMLElement;
    expect(plaque).toBeTruthy();
    expect(plaque.textContent).toContain("THRONE!");
    expect(plaque.textContent).toContain("Maya"); // rank 1 standings name
    const banner = view.container.querySelector(".champion-banner") as HTMLElement;
    expect(banner).toBeTruthy();
    expect(banner.textContent).toContain("TOURNAMENT CHAMPION");
    expect(banner.textContent).toContain("Maya");
    expect(banner.textContent).toContain("PTS");
    expect(view.container.querySelector(".burst")).toBeTruthy();
    // Auto-opened exactly once on completion (spec 4.4); champion row stamped.
    const dialog = screen.getByRole("dialog", { name: "Standings" });
    expect(dialog.textContent).toContain("THRONE");
  });

  it("subscribes to the TV stream and switches the pinned event live", async () => {
    tvMock.envelope.current = envelope(swissLiveFixture("Alpha Cup"));
    const view = render(<BracketStage mode="tv" />);
    expect(await view.findByRole("heading", { name: "Alpha Cup" })).toBeTruthy();
    expect(tvMock.handlers.current).toBeTruthy();

    tvMock.envelope.current = envelope(swissLiveFixture("Beta Cup"));
    await act(async () => {
      tvMock.handlers.current?.onTvPinned?.({ tournament_id: "t-next", revision: 9, pinned_at: 5 });
    });
    expect(await view.findByRole("heading", { name: "Beta Cup" })).toBeTruthy();

    view.unmount();
    expect(tvMock.closeCount.current).toBe(1);
  });

  it("shows the pinned-event wait state when tv has no snapshot", () => {
    const unpinned = swissLiveFixture("Alpha Cup");
    tvMock.envelope.current = {
      tournament_id: unpinned.tournament.id,
      revision: unpinned.tournament.revision,
      snapshot: null,
      me: null,
    };
    const view = render(<BracketStage mode="tv" />);
    expect(view.container.textContent).toContain("WAITING FOR THE ORGANIZER TO PIN AN EVENT");
  });
});

describe("bracket stage: symmetrical Arena layout", () => {
  it("defaults Single Elimination to Block A / Center Grand Final / Block B with the champion crown", () => {
    const view = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture()} />,
    );
    const root = view.container.querySelector(".bracket-stage") as HTMLElement;
    expect(root.dataset.layoutMode).toBe("arena");
    expect(view.container.querySelector(".bracket-canvas--arena")).toBeTruthy();
    expect(view.container.querySelector(".bracket-canvas--classic")).toBeNull();

    const arenaZone = view.container.querySelector<HTMLElement>(
      '.stage-zone--arena[data-zone="arena"]',
    );
    expect(arenaZone).toBeTruthy();
    expect(arenaZone!.classList.contains("stage-zone--projected")).toBe(false);

    expect(arenaZone!.querySelector(".arena-block-badge--left")?.textContent?.trim()).toBe("BLOCK A");
    expect(arenaZone!.querySelector(".arena-block-badge--center")?.textContent).toContain(
      "GRAND FINAL",
    );
    expect(arenaZone!.querySelector(".arena-block-badge--right")?.textContent?.trim()).toBe("BLOCK B");

    // Center round header labels the Grand Final; each wing carries two mirrored columns.
    const headers = Array.from(
      arenaZone!.querySelectorAll<HTMLElement>(".round-header"),
      (header) => [
        header.dataset.side,
        header.querySelector(".round-header__title")?.textContent,
      ] as const,
    );
    expect(headers).toContainEqual(["center", "GRAND FINAL"]);
    expect(headers.filter(([side]) => side === "left")).toHaveLength(2);
    expect(headers.filter(([side]) => side === "right")).toHaveLength(2);

    // Real match cards keep the mirrored geometry: Block A left, Block B right, final in the center.
    const finalCard = arenaZone!.querySelector<HTMLElement>(
      'article.match-card[data-match-id="final-0"]',
    );
    expect(finalCard).toBeTruthy();
    const finalLeft = Number.parseFloat(finalCard!.style.left);
    const finalRight = finalLeft + Number.parseFloat(finalCard!.style.width);
    for (const id of ["qf-0", "qf-1", "sf-0"]) {
      const card = arenaZone!.querySelector<HTMLElement>(
        `article.match-card[data-match-id="${id}"]`,
      )!;
      const left = Number.parseFloat(card.style.left);
      const right = left + Number.parseFloat(card.style.width);
      expect(right, `${id} right edge`).toBeLessThan(finalLeft);
    }
    for (const id of ["qf-2", "qf-3", "sf-1"]) {
      const card = arenaZone!.querySelector<HTMLElement>(
        `article.match-card[data-match-id="${id}"]`,
      )!;
      expect(Number.parseFloat(card.style.left), `${id} left edge`).toBeGreaterThan(finalRight);
    }

    // The Champion Crown / Throne anchors directly above the Grand Final (still TBD while live).
    const throne = arenaZone!.querySelector<HTMLElement>(".champion-plaque--arena");
    expect(throne).toBeTruthy();
    expect(throne!.classList.contains("champion-plaque--tbd")).toBe(true);
    expect(throne!.querySelector(".champion-plaque__crown")?.textContent).toBe("\u265b");
    expect(throne!.textContent).toContain("TBD CHAMPION");
    const thronePath = arenaZone!.querySelector(".arena-throne-connector__path");
    expect(thronePath).toBeTruthy();
    expect(thronePath!.getAttribute("d") ?? "").toMatch(ORTHOGONAL_PATH_PATTERN);
    expect(arenaZone!.querySelectorAll("article.match-card")).toHaveLength(7);
  });
});

describe("bracket stage: pre-drawn projected Top-Cut Arena", () => {
  it("pre-draws the projected Top-Cut bracket in Swiss Round 1 using standings seeds without inflating real match-card count", () => {
    const view = render(
      <BracketStage
        tournamentId="t-topcut-projected"
        previewSnapshot={swissRoundOneProjectionFixture()}
      />,
    );

    // The only real cards are the four Swiss Round 1 matches.
    expect(view.container.querySelectorAll("article.match-card")).toHaveLength(4);
    expect(view.container.querySelectorAll(".match-card__strip")).toHaveLength(4);

    // Swiss Round 1 renders the qualifiers first, with the full projected arena already below.
    expect(view.container.querySelector(".stage-zones--swiss-first")).toBeTruthy();
    expect(view.container.querySelector('.stage-zone--swiss[data-zone="swiss"]')).toBeTruthy();
    const arenaZone = view.container.querySelector<HTMLElement>(
      '.stage-zone--arena[data-zone="arena"]',
    );
    expect(arenaZone).toBeTruthy();
    expect(arenaZone!.classList.contains("stage-zone--projected")).toBe(true);
    expect(arenaZone!.querySelector(".stage-zone-banner__title")?.textContent).toContain(
      "CHAMPIONSHIP TOP 4 ARENA \u00b7 PROJECTED BRACKET",
    );
    // Projected slots never masquerade as real match cards.
    expect(arenaZone!.querySelectorAll("article.match-card")).toHaveLength(0);

    const projected = Array.from(
      arenaZone!.querySelectorAll<HTMLElement>("article.match-card-projected"),
    );
    expect(projected.map((card) => card.dataset.projectedId)).toEqual([
      "proj-tc-r6-m0",
      "proj-tc-r6-m1",
      "proj-tc-r7-m0",
    ]);
    for (const card of projected) {
      expect(card.dataset.projected).toBe("true");
      expect(card.querySelector(".match-card__strip")).toBeNull();
    }

    // Semifinal projections carry live standings seeds #1/#4 and #2/#3.
    const semis = projected.filter((card) =>
      card.dataset.projectedId?.startsWith("proj-tc-r6-"),
    );
    expect(
      semis.map((card) =>
        Array.from(
          card.querySelectorAll<HTMLElement>(".seat-seed-badge"),
          (badge) => badge.dataset.seed,
        ),
      ),
    ).toEqual([
      ["1", "4"],
      ["2", "3"],
    ]);
    expect(
      semis.map((card) =>
        Array.from(
          card.querySelectorAll(".match-card-projected__name"),
          (node) => node.textContent,
        ),
      ),
    ).toEqual([
      ["Ada", "Pax"],
      ["Kofi", "June"],
    ]);

    // The four Top-Cut seed chips sit on the outer lanes around the projected arena.
    expect(
      Array.from(arenaZone!.querySelectorAll<HTMLElement>(".seed-chip"), (chip) => [
        chip.dataset.side,
        chip.textContent,
      ]),
    ).toEqual([
      ["left", "#1"],
      ["left", "#4"],
      ["right", "#2"],
      ["right", "#3"],
    ]);

    // The projected tree runs all the way to the 1-match projected Grand Final.
    const finalProjected = projected.find(
      (card) => card.dataset.projectedId === "proj-tc-r7-m0",
    );
    expect(finalProjected?.textContent).toContain("TOP CUT \u2014 FINAL");
    expect(finalProjected?.textContent).toContain("TOP 4 FINAL \u2014 PROJECTED");
    expect(finalProjected?.textContent).toContain("BLOCK A WINNER");
    expect(finalProjected?.textContent).toContain("BLOCK B WINNER");
    expect(arenaZone!.querySelector(".champion-plaque--arena .champion-plaque__crown")).toBeTruthy();
  });
});

describe("bracket stage: Arena <-> Classic masthead toggle", () => {
  let storageSpies: Array<ReturnType<typeof vi.spyOn>> = [];

  beforeEach(() => {
    storageSpies = [
      vi.spyOn(Storage.prototype, "getItem"),
      vi.spyOn(Storage.prototype, "setItem"),
      vi.spyOn(Storage.prototype, "removeItem"),
      vi.spyOn(Storage.prototype, "clear"),
    ];
  });

  afterEach(() => {
    for (const spy of storageSpies) spy.mockRestore();
  });

  it("switches Arena <-> Classic from the masthead with zero localStorage/sessionStorage calls", () => {
    const view = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture()} />,
    );
    const root = view.container.querySelector(".bracket-stage") as HTMLElement;
    const masthead = view.container.querySelector(".masthead") as HTMLElement;
    expect(masthead).toBeTruthy();
    const toggle = within(masthead).getByRole("group", { name: "Bracket layout mode" });
    const arenaButton = within(toggle).getByRole("button", { name: "Arena" });
    const classicButton = within(toggle).getByRole("button", { name: "Classic" });

    expect(root.dataset.layoutMode).toBe("arena");
    expect(arenaButton.getAttribute("aria-pressed")).toBe("true");
    expect(classicButton.getAttribute("aria-pressed")).toBe("false");
    expect(arenaButton.classList.contains("is-active")).toBe(true);
    expect(classicButton.classList.contains("is-active")).toBe(false);
    expect(view.container.querySelector(".bracket-canvas--arena")).toBeTruthy();
    expect(view.container.querySelector(".bracket-canvas--classic")).toBeNull();

    fireEvent.click(classicButton);
    expect(root.dataset.layoutMode).toBe("classic");
    expect(arenaButton.getAttribute("aria-pressed")).toBe("false");
    expect(classicButton.getAttribute("aria-pressed")).toBe("true");
    expect(arenaButton.classList.contains("is-active")).toBe(false);
    expect(classicButton.classList.contains("is-active")).toBe(true);
    expect(view.container.querySelector(".bracket-canvas--classic")).toBeTruthy();
    expect(view.container.querySelector(".bracket-canvas--arena")).toBeNull();
    expect(view.container.querySelector(".stage-zone--arena")).toBeNull();
    expect(view.container.querySelectorAll("article.match-card")).toHaveLength(7);

    fireEvent.click(arenaButton);
    expect(root.dataset.layoutMode).toBe("arena");
    expect(arenaButton.getAttribute("aria-pressed")).toBe("true");
    expect(classicButton.getAttribute("aria-pressed")).toBe("false");
    expect(view.container.querySelector(".bracket-canvas--arena")).toBeTruthy();
    expect(view.container.querySelector(".bracket-canvas--classic")).toBeNull();
    expect(view.container.querySelectorAll("article.match-card")).toHaveLength(7);

    for (const spy of storageSpies) expect(spy).not.toHaveBeenCalled();
  });
});

describe("bracket stage: advancing winner connector highlight", () => {
  it("highlights every outgoing connector of CONFIRMED matches with bracket-elbow--won", () => {
    // singleElimFixture: all four quarterfinals and both semifinals are CONFIRMED.
    const view = render(
      <BracketStage tournamentId="t-single-elim" previewSnapshot={singleElimFixture()} />,
    );
    const elbows = Array.from(
      view.container.querySelectorAll<SVGPathElement>(".bracket-connectors path.bracket-elbow"),
    );
    expect(elbows).toHaveLength(6);
    for (const elbow of elbows) {
      expect(elbow.getAttribute("class")).toBe("bracket-elbow bracket-elbow--won");
      expect(elbow.getAttribute("d") ?? "").toMatch(ORTHOGONAL_PATH_PATTERN);
    }
    // The separate throne connector only highlights once the event is completed.
    const thronePath = view.container.querySelector(".arena-throne-connector__path");
    expect(thronePath?.getAttribute("class")).toBe("arena-throne-connector__path");
  });

  it("highlights ADMIN_OVERRIDE connectors and leaves non-advancing states inactive", () => {
    const active = render(
      <BracketStage
        tournamentId="t-connector-highlight"
        previewSnapshot={connectorHighlightFixture({
          qfStatuses: ["CONFIRMED", "DISPUTED", "DISPUTED", "PENDING_CONFIRM"],
          overrideQf2: true,
        })}
      />,
    );
    const elbows = () =>
      Array.from(
        active.container.querySelectorAll<SVGPathElement>(
          ".bracket-connectors path.bracket-elbow",
        ),
      );
    expect(elbows()).toHaveLength(6);
    const won = elbows().filter((path) => path.classList.contains("bracket-elbow--won"));
    // CONFIRMED qf-0 (left) and ADMIN_OVERRIDE qf-2 (right) advance.
    expect(won).toHaveLength(2);
    expect(won.map((path) => path.dataset.side).sort()).toEqual(["left", "right"]);
    const inactive = elbows().filter((path) => !path.classList.contains("bracket-elbow--won"));
    expect(inactive).toHaveLength(4);
    for (const elbow of inactive) {
      expect(elbow.getAttribute("class")).toBe("bracket-elbow");
    }
    // Both semifinals are still OPEN, so no center connector is highlighted.
    expect(
      elbows().filter(
        (path) => path.dataset.side === "center" && path.classList.contains("bracket-elbow--won"),
      ),
    ).toHaveLength(0);
    active.unmount();

    const noOverride = render(
      <BracketStage
        tournamentId="t-connector-highlight"
        previewSnapshot={connectorHighlightFixture({
          qfStatuses: ["CONFIRMED", "DISPUTED", "DISPUTED", "PENDING_CONFIRM"],
        })}
      />,
    );
    const wonWithoutOverride = Array.from(
      noOverride.container.querySelectorAll<SVGPathElement>(
        ".bracket-connectors path.bracket-elbow--won",
      ),
    );
    expect(wonWithoutOverride).toHaveLength(1);
    expect(wonWithoutOverride[0]!.dataset.side).toBe("left");
  });
});