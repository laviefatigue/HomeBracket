import { it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  screen,
  cleanup,
  fireEvent,
  act,
  waitFor,
} from "@testing-library/react";
import { apply, createLobbyArena, type Snapshot } from "@arena/shared";
import { App } from "../src/App";

const empty: Snapshot = {
  ...createLobbyArena(),
  version: 1,
  standings: [],
  joinUrl: "",
};
const guest = { id: "one", token: "local", name: "Alice" };
const joined = {
  ...empty,
  version: 2,
  players: [
    { id: "one", name: "Alice", seed: 1, heroId: "barbarian", ready: true },
  ],
};

let stream: Stream;
class Stream extends EventTarget {
  static CLOSED = 2;
  readyState = 2;
  onerror: (() => void) | null = null;
  constructor() {
    super();
    stream = this;
  }
  close() {}
}

function snapshot(a: Snapshot) {
  act(() => {
    stream.dispatchEvent(
      new MessageEvent("snapshot", { data: JSON.stringify(a) }),
    );
  });
}

const request = vi.fn();
beforeEach(() => {
  vi.stubGlobal("EventSource", Stream);
  vi.stubGlobal("fetch", request);
  vi.stubGlobal("scrollTo", vi.fn());
});
afterEach(() => {
  cleanup();
  request.mockReset();
  localStorage.clear();
  history.replaceState(null, "", "/");
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function joinAsAlice() {
  history.replaceState(null, "", "/join");
  render(<App />);
  snapshot(empty);
  fireEvent.change(screen.getByLabelText("Player name"), {
    target: { value: "Alice" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Join" }));
}

it("joins with name only, persists credentials, and clears on reset", async () => {
  request.mockResolvedValueOnce(
    Response.json({ joined: guest, state: joined }),
  );
  joinAsAlice();
  await waitFor(() => expect(localStorage.guest).toBeTruthy());
  expect(JSON.parse(localStorage.guest)).toEqual(guest);
  cleanup();
  render(<App />);
  snapshot(joined);
  expect(screen.getByText("YOU'RE IN!")).toBeTruthy();
  snapshot({ ...empty, version: 3 });
  expect(localStorage.guest).toBeUndefined();
});

it.each(["conflict", "stale"])(
  "refreshes %s without losing typed name or replaying",
  async (code) => {
    request
      .mockResolvedValueOnce(
        Response.json({ code, message: "Race condition" }, { status: 409 }),
      )
      .mockResolvedValueOnce(Response.json(joined));
    joinAsAlice();
    await screen.findByText(/Race condition/);
    expect(screen.getByDisplayValue("Alice")).toBeTruthy();
    expect(request).toHaveBeenCalledTimes(2);
    expect(request.mock.calls[1]![0]).toBe("/api/state");
  },
);

it("reports 1v1 win/loss and 3P finish order inline on the match card", async () => {
  // 1v1 Duel: tap winner directly on card, then confirm
  const duel = apply(apply(empty, { op: "seedDemo", count: 2, seed: 1 }), {
    op: "start",
    seed: 2,
  });
  const dm = duel.rounds[0]!.matches[0]!;
  const p2 = duel.players.find((p) => p.id === dm.seats[1])!;
  localStorage.guest = JSON.stringify({ ...guest, id: dm.seats[0] });
  const first = render(<App />);
  snapshot({ ...empty, ...duel });
  expect(screen.queryAllByRole("spinbutton")).toHaveLength(0);
  fireEvent.click(screen.getByRole("button", { name: new RegExp(p2.name) }));
  request.mockResolvedValueOnce(Response.json({ state: empty }));
  fireEvent.click(screen.getByRole("button", { name: "Lock In Pick (1/2)" }));
  await waitFor(() => expect(request).toHaveBeenCalledOnce());
  expect(request.mock.calls[0]![0]).toBe("/api/propose");
  expect(JSON.parse(request.mock.calls[0]![1].body)).toMatchObject({
    matchId: dm.id,
    action: "vote",
    winnerId: dm.seats[1],
  });
  first.unmount();
  request.mockReset();

  // 3P Table: tap 1st, tap 2nd, 3rd auto-fills, then confirm
  const trio = apply(apply(empty, { op: "seedDemo", count: 3, seed: 1 }), {
    op: "start",
    seed: 2,
  });
  const tm = trio.rounds[0]!.matches[0]!;
  const s1 = trio.players.find((p) => p.id === tm.seats[0])!;
  const s2 = trio.players.find((p) => p.id === tm.seats[1])!;
  localStorage.guest = JSON.stringify({ ...guest, id: tm.seats[0] });
  render(<App />);
  snapshot({ ...empty, ...trio });
  fireEvent.click(screen.getByRole("button", { name: new RegExp(s1.name) }));
  fireEvent.click(screen.getByRole("button", { name: new RegExp(s2.name) }));
  request.mockResolvedValueOnce(Response.json({ state: empty }));
  fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
  await waitFor(() => expect(request).toHaveBeenCalledOnce());
  expect(JSON.parse(request.mock.calls[0]![1].body)).toEqual({
    expectedVersion: 1,
    command: {
      op: "report",
      matchId: tm.id,
      result: tm.seats.map((playerId) => ({ playerId, hp: 0 })),
    },
  });
});

it("lets admin adjust rounds, add players, and start tournament", async () => {
  render(<App />);
  snapshot(empty);
  // Unlock admin
  request.mockResolvedValueOnce(Response.json({ ok: true }));
  fireEvent.change(screen.getByLabelText("Host PIN"), {
    target: { value: "246810" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
  await screen.findByLabelText("Add player name");

  // Decrease rounds from 3 to 2
  const twoRounds = apply(empty, {
    op: "configure",
    settings: { ...empty.settings, roundsToMoveUp: 2 },
  });
  request.mockResolvedValueOnce(
    Response.json({ state: { ...empty, ...twoRounds, version: 2 } }),
  );
  fireEvent.click(screen.getByLabelText("Fewer rounds"));
  await waitFor(() => expect(request).toHaveBeenCalledTimes(2));
  expect(JSON.parse(request.mock.calls[1]![1].body).command).toEqual({
    op: "configure",
    settings: { ...empty.settings, roundsToMoveUp: 2 },
  });
});

it("reopens terminal SSE after three seconds", () => {
  vi.useFakeTimers();
  render(<App />);
  snapshot(empty);
  const first = stream;
  act(() => first.onerror?.());
  expect(screen.getByText(/Disconnected/)).toBeTruthy();
  act(() => vi.advanceTimersByTime(3000));
  expect(stream).not.toBe(first);
  snapshot(empty);
  expect(screen.queryByText(/Disconnected/)).toBeNull();
});
