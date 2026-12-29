import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { App, resolveRoute } from "../App";
import {
  api,
  cancelSubmit,
  getJoinable,
  getSessionOrNull,
  getSnapshot,
  getTvSnapshot,
  join,
  leave,
  redeemRecovery,
  reportMatch,
  subscribeTournament,
  ApiError,
} from "../api";
import {
  COOKIE_BLOCKED_MESSAGE,
  COOKIE_DISCLOSURE,
  LEAVE_CLEAR_LABEL,
  PRIVACY_NOTICE,
  RECOVERY_CLAIM_LABEL,
  RECOVERY_UNAVAILABLE_MESSAGE,
} from "../copy/cookieDisclosure";
import type {
  MatchView,
  ParticipantSessionView,
  ParticipantView,
  SnapshotEnvelope,
  TournamentSnapshot,
  TournamentView,
} from "../contracts";
import { ParticipantPass } from "../surfaces/ParticipantPass";
import { PrivacyNotice } from "../surfaces/PrivacyNotice";
import { RecoveryPage } from "../surfaces/RecoveryPage";

/**
 * Every API call is mocked in-process: preview stories/tests never touch
 * the network, and live-flow tests drive the mocked SSE handlers by hand.
 */
const apiMocks = vi.hoisted(() => ({
  handlers: {
    current: null as null | {
      onSnapshot?: (envelope: unknown) => void;
      onStateChange?: (state: "live" | "reconnecting" | "offline") => void;
      onCompleted?: (event: unknown) => void;
    },
  },
  subscribeCalls: { current: 0 },
}));

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getSnapshot: vi.fn(),
    getJoinable: vi.fn(),
    join: vi.fn(),
    getSessionOrNull: vi.fn(),
    leave: vi.fn(),
    reportMatch: vi.fn(),
    cancelSubmit: vi.fn(),
    redeemRecovery: vi.fn(),
    subscribeTournament: vi.fn(),
    subscribeTv: vi.fn(),
    getTvSnapshot: vi.fn(),
  };
});

/* ------------------------------------------------------------------ */
/* DTO-shaped fixtures                                                 */
/* ------------------------------------------------------------------ */

const NOW = 1_800_000_000_000;
const RECOVERY_CODE = "AbCdEfGhIjKlMnOpQrStUvWxYz012345";

function player(id: string, name: string, seed: number): ParticipantView {
  return {
    id,
    display_name: name,
    seed,
    status: "ACTIVE",
    entry_round: 1,
    joined_at: NOW - 100_000,
    dropped_at: null,
  };
}

function makeTournament(
  overrides: Partial<TournamentView> = {},
): TournamentView {
  return {
    id: "t-1",
    name: "Friday Night Dice Throne",
    series_tag: "Dice Throne",
    format: "SWISS_TOP_CUT",
    state: "IN_PROGRESS",
    registration_open: true,
    round_count: 3,
    top_cut_size: 4,
    current_round: 2,
    max_participants: 32,
    revision: 7,
    created_at: NOW - 1_000_000,
    started_at: NOW - 500_000,
    completed_at: null,
    credential_purged_at: null,
    ...overrides,
  };
}

function makeMatch(overrides: Partial<MatchView> = {}): MatchView {
  return {
    id: "m-1",
    round_id: "r-2",
    round_number: 2,
    match_index: 0,
    table_number: 1,
    status: "OPEN",
    seats: [
      { slot: 0, participant_id: "p-maya" },
      { slot: 1, participant_id: "p-sam" },
    ],
    next_match_id: null,
    next_slot: null,
    winner_id: null,
    resolved_by: null,
    completed_at: null,
    submission_count: 0,
    my_submission: null,
    ...overrides,
  };
}

function makeSnapshot(
  overrides: Partial<TournamentSnapshot> = {},
): TournamentSnapshot {
  return {
    tournament: makeTournament(),
    participants: [player("p-maya", "Maya", 1), player("p-sam", "Sam", 2)],
    rounds: [],
    standings: [],
    server_time: NOW,
    ...overrides,
  };
}

function meView(
  currentMatch: MatchView | null,
  bye = false,
  participant: ParticipantView = player("p-maya", "Maya", 1),
): ParticipantSessionView {
  return {
    participant,
    session_expires_at: NOW + 43_200_000,
    current_round: { id: "r-2", number: 2, stage: "SWISS" },
    current_match: currentMatch,
    bye,
  };
}

function envelopeOf(
  me: ParticipantSessionView | null,
  snapshot: TournamentSnapshot = makeSnapshot(),
): SnapshotEnvelope {
  return {
    tournament_id: snapshot.tournament.id,
    revision: snapshot.tournament.revision,
    snapshot,
    me,
  };
}

const lobbySnapshot = () =>
  makeSnapshot({
    tournament: makeTournament({
      state: "LOBBY",
      registration_open: true,
      current_round: 0,
      revision: 3,
    }),
  });

/* ------------------------------------------------------------------ */
/* Setup                                                               */
/* ------------------------------------------------------------------ */

beforeEach(() => {
  vi.resetAllMocks();
  apiMocks.handlers.current = null;
  apiMocks.subscribeCalls.current = 0;
  window.history.replaceState(null, "", "/");

  vi.mocked(subscribeTournament).mockImplementation(
    (_tournamentId, handlers = {}) => {
      apiMocks.handlers.current =
        handlers as unknown as typeof apiMocks.handlers.current;
      apiMocks.subscribeCalls.current += 1;
      handlers.onStateChange?.("live");
      return {
        state: "live",
        close: vi.fn(),
      } as unknown as ReturnType<typeof subscribeTournament>;
    },
  );
  vi.mocked(getSnapshot).mockResolvedValue(envelopeOf(null, lobbySnapshot()));
  vi.mocked(getJoinable).mockResolvedValue({ events: [] });
  vi.mocked(getSessionOrNull).mockResolvedValue(meView(null));
  vi.mocked(join).mockResolvedValue({
    participant: player("p-maya", "Maya", 1),
    tournament_id: "t-1",
    session_expires_at: NOW + 43_200_000,
    already_joined: false,
  });
  vi.mocked(leave).mockResolvedValue({ left: true });
  vi.mocked(reportMatch).mockResolvedValue({
    match: makeMatch({ status: "PENDING_CONFIRM" }),
    submission: {
      participant_id: "p-maya",
      outcome: "WIN",
      submitted_at: NOW,
    },
    revision: 8,
  });
  vi.mocked(cancelSubmit).mockResolvedValue({
    match: makeMatch(),
    revision: 9,
  });
  vi.mocked(redeemRecovery).mockResolvedValue({
    tournament_id: "t-9",
    participant_id: "p-maya",
    display_name: "Maya",
    session_expires_at: NOW + 43_200_000,
  });
  vi.mocked(getTvSnapshot).mockResolvedValue(
    envelopeOf(null, makeSnapshot({ tournament: makeTournament({ state: "COMPLETED" }) })),
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/* ------------------------------------------------------------------ */
/* Disclosure + join flow                                              */
/* ------------------------------------------------------------------ */

describe("ParticipantPass: disclosure and join", () => {
  it("renders the canonical disclosure before the join form with aria-describedby", () => {
    const view = render(
      <ParticipantPass
        mode="event"
        tournamentId="t-1"
        previewSnapshot={envelopeOf(null, lobbySnapshot())}
      />,
    );

    const disclosure = screen.getByTestId("cookie-disclosure");
    expect(disclosure.getAttribute("id")).toBe("cookie-disclosure");
    expect(disclosure.textContent).toContain(COOKIE_DISCLOSURE.title);
    expect(disclosure.textContent).toContain(COOKIE_DISCLOSURE.body);
    const privacyLink = within(disclosure).getByRole("link", {
      name: COOKIE_DISCLOSURE.link.label,
    });
    expect(privacyLink.getAttribute("href")).toBe("/privacy");

    const input = screen.getByLabelText("Display name");
    const submit = screen.getByTestId("join-submit");
    expect(submit.textContent?.trim()).toBe(COOKIE_DISCLOSURE.buttonLabel);
    expect(input.getAttribute("maxlength")).toBe("32");
    expect(input.getAttribute("aria-describedby")).toBe("cookie-disclosure");
    expect(submit.getAttribute("aria-describedby")).toBe("cookie-disclosure");
    expect(submit.className).toContain("join-submit");

    // Disclosure precedes the submit button in DOM order.
    expect(
      disclosure.compareDocumentPosition(submit) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // A notice, not a dialog gate.
    expect(screen.queryByRole("dialog")).toBeNull();

    expect(view.container.querySelector(".participant-pass")).toBeTruthy();
  });

  it("joins with the display name and renders the CHECKED IN lobby pass", async () => {
    const joinedSnapshot = makeSnapshot({
      tournament: makeTournament({
        state: "LOBBY",
        registration_open: true,
        current_round: 0,
        revision: 4,
      }),
      participants: [player("p-maya", "Maya", 1), player("p-sam", "Sam", 2)],
    });
    vi.mocked(getSnapshot)
      .mockResolvedValueOnce(envelopeOf(null, lobbySnapshot()))
      .mockResolvedValueOnce(
        envelopeOf(meView(null), joinedSnapshot),
      );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    const input = await screen.findByLabelText("Display name");
    fireEvent.change(input, { target: { value: "  Maya  " } });
    fireEvent.click(screen.getByTestId("join-submit"));

    await waitFor(() =>
      expect(join).toHaveBeenCalledWith("t-1", "Maya"),
    );
    expect(getSessionOrNull).toHaveBeenCalledWith("t-1");
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "CHECKED IN" })).toBeTruthy(),
    );
    expect(screen.getByText("Maya")).toBeTruthy();
    expect(screen.getByText(/Waiting for Round 1 · 2 checked in/)).toBeTruthy();
    const bracket = screen.getByRole("link", { name: "View Full Bracket" });
    expect(bracket.getAttribute("href")).toBe("/t/t-1");
    expect(screen.getByRole("button", { name: LEAVE_CLEAR_LABEL })).toBeTruthy();
    expect(view.container.querySelector(".participant-pass")).toBeTruthy();
  });

  it("shows the cookie-blocked explanation (no fallback) when the cookie is dropped", async () => {
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(null, lobbySnapshot()),
    );
    vi.mocked(getSessionOrNull).mockResolvedValue(null);

    render(<ParticipantPass mode="event" tournamentId="t-1" />);
    const input = await screen.findByLabelText("Display name");
    fireEvent.change(input, { target: { value: "Maya" } });
    fireEvent.click(screen.getByTestId("join-submit"));

    await waitFor(() =>
      expect(screen.getByText(COOKIE_BLOCKED_MESSAGE)).toBeTruthy(),
    );
    expect(join).toHaveBeenCalledWith("t-1", "Maya");
    expect(getSessionOrNull).toHaveBeenCalledWith("t-1");
    // Still unjoined: disclosure and form remain, no pass is shown.
    expect(screen.getByTestId("cookie-disclosure")).toBeTruthy();
    expect(
      screen.queryByRole("heading", { name: "CHECKED IN" }),
    ).toBeNull();
    expect(screen.queryByRole("button", { name: "I WON" })).toBeNull();
  });

  it("shows a clear NAME_TAKEN error and a validation error", async () => {
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(null, lobbySnapshot()),
    );
    vi.mocked(join)
      .mockRejectedValueOnce(
        new ApiError(409, "NAME_TAKEN", "That display name is already in use."),
      )
      .mockRejectedValueOnce(
        new ApiError(400, "BAD_REQUEST", "display_name must not be empty"),
      );

    render(<ParticipantPass mode="event" tournamentId="t-1" />);
    const input = await screen.findByLabelText("Display name");
    fireEvent.change(input, { target: { value: "Maya" } });
    fireEvent.click(screen.getByTestId("join-submit"));

    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toMatch(/already in use/i),
    );

    fireEvent.change(input, { target: { value: "Maya2" } });
    fireEvent.click(screen.getByTestId("join-submit"));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toMatch(/can't be used/i),
    );
    expect(screen.getByTestId("cookie-disclosure")).toBeTruthy();
  });
});

/* ------------------------------------------------------------------ */
/* Live match pass                                                     */
/* ------------------------------------------------------------------ */

describe("ParticipantPass: live match pass", () => {
  it("shows the Table # hero, dual-confirm buttons, and cancels a pending report", async () => {
    const openSnapshot = makeSnapshot({ tournament: makeTournament({ revision: 7 }) });
    const openMatch = makeMatch({ table_number: 2, status: "OPEN" });
    const pendingMatch = makeMatch({
      table_number: 2,
      status: "PENDING_CONFIRM",
      submission_count: 1,
      my_submission: {
        participant_id: "p-maya",
        outcome: "WIN",
        submitted_at: NOW,
      },
    });
    const pendingSnapshot = makeSnapshot({ tournament: makeTournament({ revision: 8 }) });
    const reopenedSnapshot = makeSnapshot({ tournament: makeTournament({ revision: 9 }) });

    vi.mocked(getSnapshot)
      .mockResolvedValueOnce(envelopeOf(meView(openMatch), openSnapshot))
      .mockResolvedValueOnce(envelopeOf(meView(pendingMatch), pendingSnapshot))
      .mockResolvedValueOnce(envelopeOf(meView(openMatch), reopenedSnapshot));

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);

    const hero = await waitFor(() => {
      const node = view.container.querySelector(".hero-table-number");
      expect(node).toBeTruthy();
      return node as HTMLElement;
    });
    expect(hero.textContent).toBe("Table #2");
    expect(view.container.querySelector(".opponent-name")?.textContent).toBe("Sam");

    const iWon = screen.getByRole("button", { name: "I WON" });
    const samWon = screen.getByRole("button", { name: "Sam WON" });
    expect(iWon.className).toContain("btn-confirm");
    expect(samWon.className).toContain("btn-confirm");
    expect(iWon.className).toContain("btn-confirm--win");
    expect(samWon.className).toContain("btn-confirm--loss");

    fireEvent.click(iWon);
    await waitFor(() =>
      expect(reportMatch).toHaveBeenCalledWith("t-1", "m-1", "WIN"),
    );

    await waitFor(() =>
      expect(
        screen.getByText("Waiting for Sam to confirm (1/2)"),
      ).toBeTruthy(),
    );
    const cancel = screen.getByRole("button", { name: "Cancel my report" });
    expect(cancel.className).toContain("cancel-vote");
    expect(
      (screen.getByRole("button", { name: "I WON" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByRole("button", { name: "Sam WON" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);

    fireEvent.click(cancel);
    await waitFor(() =>
      expect(cancelSubmit).toHaveBeenCalledWith("t-1", "m-1"),
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "I WON" })).toBeTruthy(),
    );
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "I WON" }) as HTMLButtonElement)
          .disabled,
      ).toBe(false),
    );
  });

  it("prompts the player to confirm when the opponent reported first", async () => {
    const pendingMatch = makeMatch({
      table_number: 1,
      status: "PENDING_CONFIRM",
      submission_count: 1,
      my_submission: null,
    });
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(pendingMatch), makeSnapshot({ tournament: makeTournament({ revision: 8 }) })),
    );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await waitFor(() =>
      expect(
        screen.getByText("Opponent reported — tap to confirm your result"),
      ).toBeTruthy(),
    );
    const hero = view.container.querySelector(".hero-table-number");
    expect(hero?.textContent).toBe("Table #1");
    expect(
      (screen.getByRole("button", { name: "I WON" }) as HTMLButtonElement)
        .disabled,
    ).toBe(false);
    expect(screen.queryByRole("button", { name: "Cancel my report" })).toBeNull();
  });

  it("shows the pink MISMATCH banner when the match is DISPUTED", async () => {
    const disputed = makeMatch({ status: "DISPUTED", submission_count: 2 });
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(disputed), makeSnapshot({ tournament: makeTournament({ revision: 9 }) })),
    );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    const banner = await waitFor(() => screen.getByRole("alert"));
    expect(banner.textContent).toContain("MISMATCH");
    expect(banner.textContent).toContain("organizer will resolve");
    expect(banner.style.background).toBe("var(--pink)");
    expect(screen.queryByRole("button", { name: "I WON" })).toBeNull();
    expect(view.container.querySelector(".hero-table-number")?.textContent).toBe(
      "Table #1",
    );
  });

  it("shows the green WIN! receipt for a CONFIRMED match", async () => {
    const confirmed = makeMatch({
      status: "CONFIRMED",
      winner_id: "p-maya",
      resolved_by: "DUAL_CONFIRM",
      submission_count: 2,
    });
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(confirmed), makeSnapshot({ tournament: makeTournament({ revision: 10 }) })),
    );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await waitFor(() =>
      expect(screen.getByText(/Your result is confirmed/)).toBeTruthy(),
    );
    const receipt = view.container.querySelector(".pass-receipt");
    expect(receipt?.textContent).toContain("WIN!");
    expect(receipt?.textContent).not.toContain("Did you win?");
    expect(screen.queryByRole("button", { name: "I WON" })).toBeNull();
  });

  it("shows the BYE hero card with the auto-win copy", async () => {
    const byeMatch = makeMatch({
      status: "BYE",
      table_number: null,
      seats: [{ slot: 0, participant_id: "p-maya" }],
      winner_id: "p-maya",
      resolved_by: "BYE",
    });
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(
        meView(byeMatch, true),
        makeSnapshot({ tournament: makeTournament({ revision: 11 }) }),
      ),
    );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await waitFor(() =>
      expect(
        screen.getByText("Auto win — enjoy the break."),
      ).toBeTruthy(),
    );
    expect(view.container.querySelector(".bye-plate")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "I WON" })).toBeNull();
    expect(screen.getByRole("link", { name: "View Full Bracket" })).toBeTruthy();
  });

  it("keeps the last table through a reconnect and resyncs without re-joining", async () => {
    const openMatch = makeMatch({ table_number: 2, status: "OPEN" });
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(openMatch), makeSnapshot({ tournament: makeTournament({ revision: 7 }) })),
    );

    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await waitFor(() =>
      expect(view.container.querySelector(".hero-table-number")?.textContent).toBe(
        "Table #2",
      ),
    );
    expect(apiMocks.subscribeCalls.current).toBe(1);

    act(() => {
      apiMocks.handlers.current?.onStateChange?.("reconnecting");
    });
    expect(screen.getByRole("alert").textContent).toContain(
      "Wi-Fi hiccup — reconnecting…",
    );
    expect(view.container.querySelector(".pass-masthead .pill")?.textContent).toContain(
      "RECONNECT",
    );
    // One LIVE pill only: the top masthead, never a duplicate inside the card.
    expect(view.container.querySelector(".pass-card .conn-pill")).toBeNull();
    // Non-destructive: table and opponent stay on screen.
    expect(view.container.querySelector(".hero-table-number")?.textContent).toBe(
      "Table #2",
    );

    // A fresh snapshot arrives on reconnect: same registration, new table.
    const resynced = makeMatch({ table_number: 3, status: "OPEN" });
    act(() => {
      apiMocks.handlers.current?.onSnapshot?.(
        envelopeOf(meView(resynced), makeSnapshot({ tournament: makeTournament({ revision: 8 }) })),
      );
    });
    expect(view.container.querySelector(".hero-table-number")?.textContent).toBe(
      "Table #3",
    );
    act(() => {
      apiMocks.handlers.current?.onStateChange?.("live");
    });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(view.container.querySelector(".pass-masthead .pill")?.textContent).toContain(
      "LIVE",
    );
    expect(view.container.querySelector(".pass-card .conn-pill")).toBeNull();
    expect(join).not.toHaveBeenCalled();
    expect(apiMocks.subscribeCalls.current).toBe(1);
  });

  it("shows an unmissable pairing toast when the lobby goes live over SSE", async () => {
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(null), lobbySnapshot()),
    );
    const view = render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await screen.findByRole("heading", { name: "CHECKED IN" });

    const liveMatch = makeMatch({ id: "m-live-now", table_number: 3, status: "OPEN" });
    act(() => {
      apiMocks.handlers.current?.onSnapshot?.(
        envelopeOf(
          meView(liveMatch),
          makeSnapshot({
            tournament: makeTournament({ state: "IN_PROGRESS", revision: 12 }),
          }),
        ),
      );
    });

    expect(await screen.findByText("ROUND 2 IS LIVE!")).toBeTruthy();
    expect(screen.getByText("Head to Table #3 vs Sam")).toBeTruthy();
    expect(view.container.querySelector(".match-notice")).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "Dismiss match notification" }),
    ).toBeTruthy();
    expect(screen.getByText("ROUND 2 IS LIVE!").closest(".match-notice")?.getAttribute("role")).toBe(
      "status",
    );

    fireEvent.click(screen.getByRole("button", { name: "Dismiss match notification" }));
    expect(screen.queryByText("ROUND 2 IS LIVE!")).toBeNull();
  });

  it("Leave / Clear Pass calls the leave API and returns to the disclosure view", async () => {
    const lobbyJoined = lobbySnapshot();
    vi.mocked(getSnapshot).mockResolvedValue(
      envelopeOf(meView(null), lobbyJoined),
    );

    render(<ParticipantPass mode="event" tournamentId="t-1" />);
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "CHECKED IN" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: LEAVE_CLEAR_LABEL }));

    // Two-step confirmation: the first tap only asks, never leaves yet.
    expect(leave).not.toHaveBeenCalled();
    const confirm = screen.getByRole("group", { name: "Confirm Leave Pass" });
    expect(within(confirm).getByText("Confirm Leave Pass?")).toBeTruthy();
    expect(within(confirm).getByRole("button", { name: "Cancel" })).toBeTruthy();
    fireEvent.click(
      within(confirm).getByRole("button", { name: "Yes, clear my pass" }),
    );

    await waitFor(() => expect(leave).toHaveBeenCalledWith("t-1"));
    await waitFor(() =>
      expect(screen.getByTestId("cookie-disclosure")).toBeTruthy(),
    );
    expect(
      screen.queryByRole("heading", { name: "CHECKED IN" }),
    ).toBeNull();
    expect(screen.getByTestId("join-submit")).toBeTruthy();
  });

  it("expires the dead browser session once when a joined pass sees COMPLETED", async () => {
    const expireSpy = vi
      .spyOn(api.participant, "expireSession")
      .mockResolvedValue({ expired: true });
    const completed = makeSnapshot({
      tournament: makeTournament({ state: "COMPLETED", revision: 11 }),
    });
    vi.mocked(getSnapshot).mockResolvedValue(envelopeOf(meView(null), completed));

    render(<ParticipantPass mode="event" tournamentId="t-1" />);

    await screen.findByText(/Pass expired — this browser is disconnected/);
    await waitFor(() => expect(expireSpy).toHaveBeenCalledWith("t-1"));
    expect(expireSpy).toHaveBeenCalledTimes(1);
    expireSpy.mockRestore();
  });

  it("never calls expireSession in preview mode", () => {
    const expireSpy = vi
      .spyOn(api.participant, "expireSession")
      .mockResolvedValue({ expired: true });
    const completed = makeSnapshot({
      tournament: makeTournament({ state: "COMPLETED", revision: 11 }),
    });

    render(
      <ParticipantPass
        mode="event"
        tournamentId="t-1"
        previewSnapshot={envelopeOf(meView(null), completed)}
      />,
    );

    expect(screen.getByText(/Pass expired — this browser is disconnected/)).toBeTruthy();
    expect(expireSpy).not.toHaveBeenCalled();
    expireSpy.mockRestore();
  });
});

/* ------------------------------------------------------------------ */
/* Recovery page                                                       */
/* ------------------------------------------------------------------ */

describe("RecoveryPage (/r/:code)", () => {
  it("renders the confirmation card and GET makes zero network calls", () => {
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockRejectedValue(new Error("network disabled in test"));
    render(<RecoveryPage code={RECOVERY_CODE} />);

    expect(
      screen.getByText(
        /Claim your tournament pass on this device\. Your previous device will be disconnected\./,
      ),
    ).toBeTruthy();
    expect(redeemRecovery).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
    const claim = screen.getByRole("button", { name: RECOVERY_CLAIM_LABEL });
    expect(claim.className).toContain("claim-pass");
    fetchSpy.mockRestore();
  });

  it("only POSTs the code after Claim My Pass and navigates to /t/:id/join", async () => {
    render(<RecoveryPage code={RECOVERY_CODE} />);
    expect(redeemRecovery).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: RECOVERY_CLAIM_LABEL }));
    await waitFor(() =>
      expect(redeemRecovery).toHaveBeenCalledWith(RECOVERY_CODE),
    );
    await waitFor(() =>
      expect(window.location.pathname).toBe("/t/t-9/join"),
    );
  });

  it("shows the dead-end card on 410 RECOVERY_UNAVAILABLE", async () => {
    vi.mocked(redeemRecovery).mockRejectedValue(
      new ApiError(410, "RECOVERY_UNAVAILABLE", "Recovery link is no longer valid"),
    );
    render(<RecoveryPage code={RECOVERY_CODE} />);
    fireEvent.click(screen.getByRole("button", { name: RECOVERY_CLAIM_LABEL }));

    await waitFor(() =>
      expect(screen.getByText(RECOVERY_UNAVAILABLE_MESSAGE)).toBeTruthy(),
    );
    expect(
      screen.queryByRole("button", { name: RECOVERY_CLAIM_LABEL }),
    ).toBeNull();
    expect(screen.getByRole("link", { name: /front counter/i })).toBeTruthy();
  });

  it("treats a malformed or empty code as a dead end without calling the API", () => {
    render(<RecoveryPage code="not-a-real-code" />);
    expect(screen.getByText(RECOVERY_UNAVAILABLE_MESSAGE)).toBeTruthy();
    expect(redeemRecovery).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: RECOVERY_CLAIM_LABEL }),
    ).toBeNull();
  });

  it("keeps preview fixtures inert", () => {
    render(<RecoveryPage code={RECOVERY_CODE} previewState="confirm" />);
    fireEvent.click(screen.getByRole("button", { name: RECOVERY_CLAIM_LABEL }));
    expect(redeemRecovery).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: RECOVERY_CLAIM_LABEL }),
    ).toBeTruthy();
  });
});

/* ------------------------------------------------------------------ */
/* Privacy notice + router                                             */
/* ------------------------------------------------------------------ */

describe("PrivacyNotice (/privacy)", () => {
  it("renders the Art. 13 notice from the canonical copy with a back link", () => {
    render(<PrivacyNotice />);
    expect(
      screen.getByRole("heading", { level: 1, name: PRIVACY_NOTICE.title }),
    ).toBeTruthy();
    expect(screen.getByText(PRIVACY_NOTICE.intro)).toBeTruthy();
    for (const section of PRIVACY_NOTICE.sections) {
      expect(
        screen.getByRole("heading", { level: 2, name: section.heading }),
      ).toBeTruthy();
    }
    const back = screen.getByRole("link", { name: /Back to join/i });
    expect(back.getAttribute("href")).toBe("/join");
  });
});

describe("App router", () => {
  it("resolves every canonical route", () => {
    expect(resolveRoute("/")).toEqual({ name: "workspace", tournamentId: null });
    expect(resolveRoute("/tv")).toEqual({ name: "tv" });
    expect(resolveRoute("/t/abc")).toEqual({ name: "workspace", tournamentId: "abc" });
    expect(resolveRoute("/t/abc/display")).toEqual({ name: "display", tournamentId: "abc" });
    expect(resolveRoute("/join")).toEqual({ name: "join-counter" });
    expect(resolveRoute("/t/abc/join")).toEqual({
      name: "join-event",
      tournamentId: "abc",
    });
    expect(resolveRoute("/t/abc/join/")).toEqual({
      name: "join-event",
      tournamentId: "abc",
    });
    expect(resolveRoute("/r/code123")).toEqual({
      name: "recovery",
      code: "code123",
    });
    expect(resolveRoute("/admin")).toEqual({ name: "admin" });
    expect(resolveRoute("/privacy")).toEqual({ name: "privacy" });
    expect(resolveRoute("/not-a-route")).toEqual({ name: "not-found" });
  });

  it("renders /privacy through the router", () => {
    window.history.replaceState(null, "", "/privacy");
    render(<App />);
    expect(
      screen.getByRole("heading", { level: 1, name: PRIVACY_NOTICE.title }),
    ).toBeTruthy();
  });

  it("renders the no-event counter card on /join", async () => {
    vi.mocked(getJoinable).mockResolvedValue({ events: [] });
    window.history.replaceState(null, "", "/join");
    render(<App />);
    await waitFor(() =>
      expect(
        screen.getByText("No event open for check-in right now"),
      ).toBeTruthy(),
    );
    const tvLink = screen.getByRole("link", { name: /shop TV/i });
    expect(tvLink.getAttribute("href")).toBe("/tv");
  });

  it("renders the event pass disclosure on /t/:id/join", async () => {
    window.history.replaceState(null, "", "/t/t-1/join");
    render(<App />);
    await waitFor(() =>
      expect(screen.getByTestId("cookie-disclosure")).toBeTruthy(),
    );
    expect(getSnapshot).toHaveBeenCalledWith("t-1");
  });
});

/* ------------------------------------------------------------------ */
/* Zero browser storage                                               */
/* ------------------------------------------------------------------ */

describe("zero browser storage calls", () => {
  it("never touches Storage while rendering and driving the pass, recovery and privacy", () => {
    const storageSpies = [
      vi.spyOn(Storage.prototype, "getItem"),
      vi.spyOn(Storage.prototype, "setItem"),
      vi.spyOn(Storage.prototype, "removeItem"),
      vi.spyOn(Storage.prototype, "clear"),
    ];

    const env = envelopeOf(meView(makeMatch({ status: "OPEN" })));
    const pass = render(
      <ParticipantPass mode="event" tournamentId="t-1" previewSnapshot={env} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "I WON" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel my report" }));
    expect(screen.getByText("Did you win?")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: LEAVE_CLEAR_LABEL }));
    fireEvent.click(screen.getByRole("button", { name: "Yes, clear my pass" }));
    expect(screen.getByTestId("cookie-disclosure")).toBeTruthy();
    pass.unmount();

    render(<RecoveryPage code={RECOVERY_CODE} previewState="confirm" />);
    render(<PrivacyNotice />);

    for (const spy of storageSpies) {
      expect(spy).not.toHaveBeenCalled();
    }
  });
});
