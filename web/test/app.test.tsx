import { it, expect, vi, afterEach } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { readFileSync, readdirSync } from "node:fs";
import { createLobbyArena, HEROES } from "@arena/shared";
import { App, sync } from "../src/App";
import { comicPopSkin } from "../src/skin/comicPopSkin";

const a = { ...createLobbyArena(), version: 4, standings: [], joinUrl: "" };

const PALETTE_TOKENS = [
  "paper",
  "card",
  "ink",
  "muted",
  "gold",
  "pink",
  "cyan",
  "win",
  "purple",
  "twilight",
  "amber",
];

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});

it("blocks new joins at 24-player capacity on /join", () => {
  vi.stubGlobal("scrollTo", vi.fn());
  render(
    <App
      previewPath="/join"
      preview={{
        ...a,
        players: HEROES.map((h, i) => ({
          id: String(i),
          seed: i,
          name: "Player " + i,
          ready: true,
          heroId: h.id,
        })),
      }}
    />,
  );
  expect(screen.getByText("Full (24 / 24)")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Join" }).hasAttribute("disabled")).toBe(true);
});

it("covers the entire roster with unique inked paths", () => {
  expect(new Set(HEROES.map((h) => comicPopSkin[h.id]?.path)).size).toBe(24);
  for (const h of HEROES) {
    const s = comicPopSkin[h.id]!;
    expect(s.path).toMatch(/^M/);
    for (const token of [s.accent, s.secondary])
      expect(PALETTE_TOKENS).toContain(token);
  }
});

it("ships offline without forbidden inks or soft shadows", () => {
  for (const path of [
    ...readdirSync("src", { recursive: true, encoding: "utf8" })
      .filter((x) => /\.(tsx?|css)$/.test(x))
      .map((x) => "src/" + x),
    "dist/index.html",
  ]) {
    const text = readFileSync(path, "utf8");
    expect(text).not.toMatch(/#000000|https?:\/\/|drop-shadow/i);
    for (const [, shadow] of text.matchAll(
      /(?:box-shadow|--hard|--chip|--big):([^;}]+)/g,
    ))
      expect(shadow!.trim()).toMatch(
        /^(var|none|[\d.]+(?:px)? [\d.]+(?:px)? 0 )/,
      );
  }
});

it("reconnects on equal snapshot and skips stale changes", () => {
  const s = { connected: false, a };
  expect(sync(s, { event: "snapshot", data: a }).connected).toBe(true);
  for (const version of [3, 4])
    expect(sync(s, { event: "changed", data: { ...a, version } })).toBe(s);
});

it("starts disconnected and locked", () => {
  vi.stubGlobal(
    "EventSource",
    class extends EventTarget {
      close() {}
    },
  );
  render(<App />);
  expect(screen.getByText("Unlock").hasAttribute("disabled")).toBe(true);
  expect(screen.getByText(/Offline/)).toBeTruthy();
});
