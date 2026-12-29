import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { AppWorkspace } from "../surfaces/AppWorkspace";
import { api, getConfigWithDemo } from "../api";
import type {
  MatchView,
  ParticipantView,
  RoundView,
  ServerConfigResponse,
  StandingRow,
  TournamentSnapshot,
  TournamentSummary,
  TournamentView,
} from "../contracts";

/* ------------------------------------------------------------------ */
/* DTO-shaped preview fixtures (zero network, preview mode)            */
/* ------------------------------------------------------------------ */

function makeSummary(
  overrides: Partial<TournamentSummary> & Pick<TournamentSummary, "id" | "name">,
): TournamentSummary {
  return {
    series_tag: "Friday",
    format: "SWISS_TOP_CUT",
    state: "LOBBY",
    registration_open: true,
    round_count: 3,
    top_cut_size: null,
    current_round: 0,
    participant_count: 0,
    revision: 1,
    created_at: 0,
    started_at: null,
    completed_at: null,
    credential_purged_at: null,
    preset_id: null,
    seed: 0,
    tables_count: null,
    archived_at: null,
    ...overrides,
  };
}

function makeParticipant(id: string, displayName: string, seed: number): ParticipantView {
  return {
    id,
    display_name: displayName,
    seed,
    status: "ACTIVE",
    entry_round: 1,
    joined_at: 0,
    dropped_at: null,
  };
}

function makeView(tournament: TournamentSummary): TournamentView {
  return {
    id: tournament.id,
    name: tournament.name,
    series_tag: tournament.series_tag,
    format: tournament.format,
    state: tournament.state,
    registration_open: tournament.registration_open,
    round_count: tournament.round_count,
    top_cut_size: tournament.top_cut_size,
    current_round: tournament.current_round,
    max_participants: 64,
    revision: tournament.revision,
    created_at: tournament.created_at,
    started_at: tournament.started_at,
    completed_at: tournament.completed_at,
    credential_purged_at: tournament.credential_purged_at,
  };
}

function makeSnapshot(
  tournament: TournamentSummary,
  participants: ParticipantView[],
  rounds: RoundView[],
): TournamentSnapshot {
  const standings: StandingRow[] = participants.map((participant, index) => ({
    rank: index + 1,
    participant_id: participant.id,
    display_name: participant.display_name,
    seed: participant.seed,
    status: "ACTIVE",
    match_points: 0,
    wins: 0,
    losses: 0,
    byes: 0,
    omw_pct: 0,
    oomw_pct: 0,
  }));
  return {
    tournament: makeView(tournament),
    participants,
    rounds,
    standings,
    server_time: 0,
  };
}

const players = [makeParticipant("p-maya", "Maya", 1), makeParticipant("p-sam", "Sam", 2)];

const lobbySummary = makeSummary({
  id: "t-lobby",
  name: "Friday Night Swiss",
  state: "LOBBY",
  registration_open: true,
  participant_count: players.length,
});
const lobbySnapshot = makeSnapshot(lobbySummary, players, []);

const liveSummary = makeSummary({
  id: "t-live",
  name: "Friday Night Swiss Live",
  state: "IN_PROGRESS",
  registration_open: false,
  current_round: 1,
  started_at: 1,
  participant_count: players.length,
});
const liveMatch: MatchView = {
  id: "m-1",
  round_id: "r-1",
  round_number: 1,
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
};
const liveRound: RoundView = {
  id: "r-1",
  number: 1,
  stage: "SWISS",
  status: "ACTIVE",
  forced_rematch: false,
  created_at: 0,
  completed_at: null,
  matches: [liveMatch],
};
const liveSnapshot = makeSnapshot(liveSummary, players, [liveRound]);

const tournaments = [liveSummary, lobbySummary];

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

/* ------------------------------------------------------------------ */
/* Preview mode demo chrome                                            */
/* ------------------------------------------------------------------ */

describe("demo mode: production (no demoMode) renders zero demo chrome", () => {
  it("shows no demo banner, buttons or live phone iframe", () => {
    render(
      <AppWorkspace
        previewData={{
          authenticated: true,
          tournaments,
          selectedTournamentId: "t-lobby",
          snapshot: lobbySnapshot,
        }}
      />,
    );

    expect(screen.queryByText("DEMO MODE")).toBeNull();
    expect(screen.queryByTestId("demo-reset-btn")).toBeNull();
    expect(screen.queryByTestId("demo-walk-in")).toBeNull();
    expect(screen.queryByTestId("demo-sim-reports")).toBeNull();
    expect(screen.queryByTestId("demo-phone-toggle")).toBeNull();
    expect(screen.queryByTestId("demo-enter-organizer")).toBeNull();
    expect(screen.queryByText("Reset Data")).toBeNull();
    expect(screen.queryByText("+ Simulate Walk-In")).toBeNull();
    expect(screen.queryByText("Simulate Player Reports")).toBeNull();
    expect(screen.queryByText("Live Phone Preview")).toBeNull();
    expect(screen.queryByText("Enter Demo Organizer")).toBeNull();
    expect(document.querySelector("iframe")).toBeNull();
    expect(screen.queryByTestId("demo-phone-drawer")).toBeNull();
  });
});

describe("demo mode: banner and contextual controls", () => {
  it("renders DEMO MODE, Reset Data, + Simulate Walk-In and Live Phone Preview in LOBBY", () => {
    render(
      <AppWorkspace
        previewData={{
          demoMode: true,
          authenticated: true,
          tournaments,
          selectedTournamentId: "t-lobby",
          snapshot: lobbySnapshot,
        }}
      />,
    );

    expect(screen.getByText("DEMO MODE")).toBeTruthy();
    expect(screen.getByTestId("demo-banner")).toBeTruthy();
    expect(screen.getByTestId("demo-reset-btn").textContent).toBe("Reset Data");
    expect(screen.getByTestId("demo-walk-in").textContent).toBe("+ Simulate Walk-In");
    expect(screen.getByTestId("demo-phone-toggle").textContent).toBe("Live Phone Preview");
    expect(screen.queryByTestId("demo-sim-reports")).toBeNull();
    expect(screen.queryByTestId("demo-enter-organizer")).toBeNull();
    // Lobby roster header also carries the demo walk-in shortcut.
    expect(screen.getAllByRole("button", { name: "+ Simulate Walk-In" }).length).toBeGreaterThanOrEqual(2);
    expect(screen.getByRole("heading", { name: "LIVE" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "REGISTERING" })).toBeTruthy();
  });

  it("renders Simulate Player Reports and Live Phone Preview in IN_PROGRESS", () => {
    render(
      <AppWorkspace
        previewData={{
          demoMode: true,
          authenticated: true,
          tournaments,
          selectedTournamentId: "t-live",
          snapshot: liveSnapshot,
        }}
      />,
    );

    expect(screen.getByText("DEMO MODE")).toBeTruthy();
    expect(screen.getByTestId("demo-sim-reports").textContent).toBe("Simulate Player Reports");
    expect(screen.getByTestId("demo-phone-toggle")).toBeTruthy();
    expect(screen.queryByTestId("demo-walk-in")).toBeNull();
  });

  it("offers a one-click Enter Demo Organizer when locked", () => {
    render(
      <AppWorkspace
        previewData={{
          demoMode: true,
          authenticated: false,
          tournaments,
          selectedTournamentId: "t-lobby",
          snapshot: lobbySnapshot,
        }}
      />,
    );

    const enter = screen.getByTestId("demo-enter-organizer");
    expect(enter.textContent).toBe("Enter Demo Organizer");
    expect(screen.getByTestId("demo-rail-enter-organizer")).toBeTruthy();
    expect(screen.queryByTestId("demo-walk-in")).toBeNull();
    expect(screen.queryByTestId("demo-sim-reports")).toBeNull();

    fireEvent.click(enter);

    expect(screen.getByTestId("organizer-active")).toBeTruthy();
    expect(screen.queryByTestId("demo-enter-organizer")).toBeNull();
    expect(screen.getByTestId("demo-walk-in")).toBeTruthy();
  });
});

describe("demo mode: live phone preview", () => {
  it("mounts the 390x844 iframe pointing at /t/<id>/join when toggled", () => {
    render(
      <AppWorkspace
        previewData={{
          demoMode: true,
          authenticated: true,
          tournaments,
          selectedTournamentId: "t-lobby",
          snapshot: lobbySnapshot,
        }}
      />,
    );

    const toggle = screen.getByTestId("demo-phone-toggle");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(document.querySelector("iframe")).toBeNull();

    fireEvent.click(toggle);

    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    const drawer = screen.getByTestId("demo-phone-drawer");
    expect(drawer).toBeTruthy();
    expect(screen.getByText("LIVE PHONE · 390×844")).toBeTruthy();

    const iframe = screen.getByTitle("Live player phone preview") as HTMLIFrameElement;
    expect(iframe.getAttribute("src")).toBe("/t/t-lobby/join");
    expect(iframe.getAttribute("width")).toBe("390");
    expect(iframe.getAttribute("height")).toBe("844");
    expect(drawer.contains(iframe)).toBe(true);

    const select = screen.getByLabelText("Demo phone player") as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.textContent)).toEqual([
      "Fresh Join Screen",
      "Maya",
      "Sam",
    ]);
    // First seeded player is adopted automatically when the drawer opens.
    expect(select.value).toBe("p-maya");

    fireEvent.change(select, { target: { value: "p-sam" } });
    expect(select.value).toBe("p-sam");
    fireEvent.change(select, { target: { value: "" } });
    expect(select.value).toBe("");

    fireEvent.click(screen.getByRole("button", { name: "Close phone preview" }));
    expect(screen.queryByTitle("Live player phone preview")).toBeNull();
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
  });

  it("keeps the phone hidden in Present mode", () => {
    render(
      <AppWorkspace
        previewData={{
          demoMode: true,
          authenticated: true,
          tournaments,
          selectedTournamentId: "t-lobby",
          snapshot: lobbySnapshot,
          initialPresent: true,
        }}
      />,
    );

    expect(screen.queryByText("DEMO MODE")).toBeNull();
    expect(screen.queryByTestId("demo-phone-toggle")).toBeNull();
    expect(document.querySelector("iframe")).toBeNull();
  });
});

/* ------------------------------------------------------------------ */
/* Demo API client (fetch stubbed, no real network)                    */
/* ------------------------------------------------------------------ */

describe("demo api client", () => {
  it("reads the demo header and posts JSON same-origin requests to every demo route", async () => {
    const fetchSpy = vi.fn(async (input: unknown, _init?: RequestInit) => {
      const url = String(input);
      let payload: unknown = { ok: true, participant_id: "p-maya" };
      if (url === "/api/config") payload = { api_version: 1 };
      else if (url === "/api/demo/unlock") payload = { authenticated: true, expires_at: 1 };
      else if (url === "/api/demo/reset") {
        payload = { ok: true, lobby_id: "t-lobby", live_id: "t-live", past_id: "t-past" };
      } else if (url.endsWith("/walk-in")) {
        payload = { participant: players[0], revision: 4 };
      } else if (url.endsWith("/simulate-reports")) {
        payload = { summary: "Reports in", actions: ["a"], revision: 5 };
      }
      return {
        ok: true,
        status: 200,
        text: async () => JSON.stringify(payload),
        headers: {
          get: (name: string) => (name === "X-HomeBracket-Demo" ? "1" : null),
        },
      } as unknown as Response;
    });
    vi.stubGlobal("fetch", fetchSpy);

    const probe = await getConfigWithDemo();
    expect(probe.demoMode).toBe(true);
    expect((probe.config as ServerConfigResponse).api_version).toBe(1);

    await api.demo.unlock();
    await api.demo.reset();
    await api.demo.walkIn("t-lobby");
    await api.demo.simulateReports("t-live");
    await api.demo.setPhoneSession("t-lobby", "p-maya");

    const calls = fetchSpy.mock.calls.map(([input, init]) => ({
      url: String(input),
      init: (init ?? {}) as RequestInit,
    }));
    const posts = calls.filter((call) => call.init.method === "POST");
    expect(posts.map((call) => call.url)).toEqual([
      "/api/demo/unlock",
      "/api/demo/reset",
      "/api/demo/t/t-lobby/walk-in",
      "/api/demo/t/t-live/simulate-reports",
      "/api/demo/t/t-lobby/phone-session",
    ]);
    for (const call of posts) {
      expect(call.init.credentials).toBe("same-origin");
      expect((call.init.headers as Record<string, string>)["Content-Type"]).toBe(
        "application/json",
      );
      expect(call.init.body).toBeTypeOf("string");
    }
    expect(JSON.parse(posts[4]!.init.body as string)).toEqual({ participant_id: "p-maya" });
    expect(JSON.parse(posts[0]!.init.body as string)).toEqual({});
    expect(JSON.parse(posts[1]!.init.body as string)).toEqual({});
    expect(JSON.parse(posts[2]!.init.body as string)).toEqual({});
    expect(JSON.parse(posts[3]!.init.body as string)).toEqual({});
  });
});
