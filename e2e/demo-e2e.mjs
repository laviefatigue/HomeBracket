#!/usr/bin/env node
/**
 * HomeBracket Demo Mode E2E + showcase capture.
 *
 * Self-contained Node + Playwright runner that spawns the compiled release
 * binary as \`homebracket --demo --addr 127.0.0.1:<free_port>\` with
 * cwd = os.tmpdir(), NO HB_WEB_DIST and NO HB_ADMIN_PASSCODE. Demo Mode seeds
 * four events in a throwaway in-memory SQLite database and serves the
 * compile-time embedded web shell standalone.
 *
 * The suite drives one organizer laptop context (1440x900), its same-origin
 * Live Phone Preview iframe (390x844) and, with --capture, a clean phone tab
 * plus a cast display tab.
 *
 * Strict listeners assert zero uncaught page errors, zero external
 * (non-loopback/data/blob) requests and zero localStorage/sessionStorage
 * entries. The single documented locked GET /api/admin/session 401 browser
 * resource log (the organizer desk probes its session on mount before Demo
 * Mode auto-unlocks) is allowlisted, exactly as in e2e/homebracket-e2e.mjs.
 *
 * Usage:
 *   node e2e/demo-e2e.mjs              # E2E assertions only
 *   node e2e/demo-e2e.mjs --capture    # also write docs/images/* + the WebP walkthrough
 */

import { spawn, spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";
import os from "node:os";
import fs from "node:fs";
import net from "node:net";
import assert from "node:assert/strict";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..");
const WEB_DIR = path.join(REPO, "web");
const IMG_DIR = path.join(REPO, "docs", "images");
const BINARY = path.join(
  REPO,
  "target",
  "release",
  process.platform === "win32" ? "homebracket.exe" : "homebracket",
);
const CAPTURE = process.argv.includes("--capture");

const DEMO_PASSCODE = "demo-organizer-2026";
const EVENT_NAMES = {
  lobby: "Friday Night Swiss",
  live: "Store Championship",
  past: "Summer Showdown",
  knockout: "Holiday Knockout",
};
const LOBBY_PLAYERS = ["Maya", "Sam", "Rin", "Diego", "Ada"];
const WALK_IN_PLAYER = "Kofi";
const PLAYER_COOKIE_PREFIX = "hb_p_";

const LITERAL_ZERO_CONSOLE = process.env.HB_E2E_LITERAL_ZERO_CONSOLE === "1";
const EXPECTED_AUTH_PROBE_LOG_TEXT =
  "Failed to load resource: the server responded with a status of 401 (Unauthorized)";

const ALLOWED_HOSTS = new Set(["127.0.0.1", "localhost", "::1", "[::1]"]);
const LOCAL_PROTOCOLS = new Set(["data:", "blob:"]);

const webRequire = createRequire(path.join(WEB_DIR, "package.json"));
const { chromium } = webRequire("playwright");

/* ------------------------------------------------------------------ */
/* State, telemetry, results                                          */
/* ------------------------------------------------------------------ */

const startedAt = Date.now();

const S = {
  tmpDir: null,
  framesDir: null,
  port: null,
  base: null,
  child: null,
  childExit: null,
  childExited: false,
  serverLog: [],
  organizer: null,
  page: null,
  phone: null,
  ids: null,
  captured: [],
  shots: [],
};

const telemetry = {
  consoleErrors: [],
  pageErrors: [],
  externalRequests: [],
  totalRequests: 0,
  requestsByHost: {},
};

const registry = []; // { label, context, storageVerified }
const listenedPages = new WeakSet();
let browser = null;
const results = [];

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function isAllowedUrl(raw) {
  let url;
  try {
    url = new URL(raw);
  } catch {
    return false;
  }
  if (LOCAL_PROTOCOLS.has(url.protocol)) return true;
  if (url.protocol === "http:" || url.protocol === "https:") return ALLOWED_HOSTS.has(url.hostname);
  return false;
}

function listenPage(page, label) {
  if (listenedPages.has(page)) return;
  listenedPages.add(page);
  page.on("console", (message) => {
    if (message.type() === "error") {
      telemetry.consoleErrors.push({
        label,
        url: page.url(),
        text: message.text(),
        location: message.location(),
      });
    }
  });
  page.on("pageerror", (error) => {
    telemetry.pageErrors.push({
      label,
      url: page.url(),
      message: String(error?.message ?? error),
      stack: error?.stack,
    });
  });
}

function trackContext(context, label) {
  registry.push({ label, context, storageVerified: false });
  context.on("page", (page) => listenPage(page, label));
  context.on("request", (request) => {
    telemetry.totalRequests += 1;
    const raw = request.url();
    let key = "invalid";
    try {
      const url = new URL(raw);
      key = url.protocol === "http:" || url.protocol === "https:" ? url.host : url.protocol;
    } catch {
      /* keep invalid */
    }
    telemetry.requestsByHost[key] = (telemetry.requestsByHost[key] ?? 0) + 1;
    if (!isAllowedUrl(raw)) {
      telemetry.externalRequests.push({
        label,
        method: request.method(),
        url: raw,
        resourceType: request.resourceType(),
      });
    }
  });
}

async function makeContext(label, options = {}) {
  assert.ok(browser, "browser must be launched before creating contexts");
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    ...options,
  });
  trackContext(context, label);
  return context;
}

async function openPage(context, label, url) {
  const page = await context.newPage();
  listenPage(page, label);
  if (url) await page.goto(url, { waitUntil: "domcontentloaded" });
  return page;
}

/** Assert 0 localStorage/sessionStorage entries on a live context. */
async function assertNoBrowserStorage(context, label) {
  let state;
  try {
    state = await context.storageState();
  } catch (error) {
    throw new Error(label + ": could not read storageState: " + error.message);
  }
  for (const origin of state.origins ?? []) {
    assert.equal(
      (origin.localStorage ?? []).length,
      0,
      label + ": localStorage must be empty for " + origin.origin,
    );
  }
  for (const page of context.pages()) {
    if (page.isClosed()) continue;
    const counts = await page.evaluate(() => ({
      local: Object.keys(window.localStorage).length,
      session: Object.keys(window.sessionStorage).length,
    }));
    assert.equal(counts.local, 0, label + ": localStorage entries found on " + page.url());
    assert.equal(counts.session, 0, label + ": sessionStorage entries found on " + page.url());
  }
}

/** Mark a context's storage as already verified so globalInvariants skips it after close. */
function markStorageVerified(context) {
  const entry = registry.find((candidate) => candidate.context === context);
  if (entry) entry.storageVerified = true;
}

/** Named resource log that is deliberate and documented (locked session probe). */
function isExpectedAuthProbeConsoleError(entry) {
  if (LITERAL_ZERO_CONSOLE) return false;
  if (entry.label !== "organizer-laptop") return false;
  if (entry.text !== EXPECTED_AUTH_PROBE_LOG_TEXT) return false;
  try {
    return new URL(entry.location?.url ?? "").pathname === "/api/admin/session";
  } catch {
    return false;
  }
}

function splitConsoleErrors() {
  const expected = [];
  const unexpected = [];
  for (const entry of telemetry.consoleErrors) {
    (isExpectedAuthProbeConsoleError(entry) ? expected : unexpected).push(entry);
  }
  return { expected, unexpected };
}

/* ------------------------------------------------------------------ */
/* Generic helpers                                                    */
/* ------------------------------------------------------------------ */

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      const port = typeof address === "object" && address ? address.port : null;
      server.close((error) => {
        if (error) reject(error);
        else if (port === null) reject(new Error("could not determine a free port"));
        else resolve(port);
      });
    });
  });
}

async function waitFor(fn, { timeout = 15000, interval = 100, label = "condition" } = {}) {
  const deadline = Date.now() + timeout;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const value = await fn();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await sleep(interval);
  }
  const extra = lastError ? " (last error: " + lastError.message + ")" : "";
  throw new Error("Timed out after " + timeout + "ms waiting for " + label + extra);
}

function normalizeText(value) {
  return String(value ?? "").replace(/\s+/g, " ").trim();
}

async function textOf(locator) {
  const first = locator.first();
  if ((await first.count()) === 0) return "";
  return normalizeText(await first.textContent());
}

async function waitForText(locator, expected, { timeout = 15000, interval = 100, exact = false, label } = {}) {
  return waitFor(
    async () => {
      const text = await textOf(locator);
      if (!text) return false;
      if (expected instanceof RegExp) return expected.test(text) ? text : false;
      if (exact) return text === expected ? text : false;
      return text.includes(expected) ? text : false;
    },
    {
      timeout,
      interval,
      label: label ?? "text " + String(expected) + " in " + locator,
    },
  );
}

function safeJson(text) {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

async function apiResult(promise) {
  const response = await promise;
  const text = await response.text();
  return {
    status: response.status(),
    headers: response.headers(),
    text,
    body: safeJson(text),
  };
}

async function ctxGetJson(context, urlPath) {
  return apiResult(
    context.request.get(S.base + urlPath, { headers: { Accept: "application/json" } }),
  );
}

/** Public snapshot envelope ({ tournament_id, revision, snapshot, me }). */
async function publicSnapshot(context, tournamentId) {
  const result = await ctxGetJson(
    context,
    "/api/t/" + encodeURIComponent(tournamentId) + "/snapshot",
  );
  assert.equal(result.status, 200, "snapshot GET should return 200 for " + tournamentId);
  assert.ok(result.body && typeof result.body === "object", "snapshot envelope must be JSON");
  return result;
}

async function adminTournamentList(context) {
  const result = await ctxGetJson(context, "/api/admin/tournaments");
  assert.equal(result.status, 200, "admin tournament list should return 200");
  assert.ok(Array.isArray(result.body?.tournaments), "tournament list shape");
  return result.body.tournaments;
}

async function eventIds(context) {
  const list = await adminTournamentList(context);
  const byName = new Map(list.map((t) => [t.name, t]));
  for (const name of Object.values(EVENT_NAMES)) {
    assert.ok(byName.has(name), "seeded event missing: " + name);
  }
  return {
    lobby: byName.get(EVENT_NAMES.lobby).id,
    live: byName.get(EVENT_NAMES.live).id,
    past: byName.get(EVENT_NAMES.past).id,
    knockout: byName.get(EVENT_NAMES.knockout).id,
    list,
  };
}

function stripDemoEnv() {
  const env = { ...process.env };
  for (const key of [
    "HB_WEB_DIST",
    "HB_DB_PATH",
    "HB_DATA_DIR",
    "HB_BIND_ADDR",
    "PORT",
    "HB_PUBLIC_URL",
    "PUBLIC_URL",
    "HB_COOKIE_SECURE",
    "HB_TRUST_FORWARDED_PROTO",
    "HB_MAX_SSE",
    "HB_ADMIN_PASSCODE",
    "HB_DEMO_MODE",
  ]) {
    delete env[key];
  }
  return env;
}

async function settle(page, ms = 450) {
  await page
    .evaluate(() => (document.fonts && document.fonts.ready) || Promise.resolve())
    .catch(() => {});
  if (ms > 0) await sleep(ms);
}

function pngSize(file) {
  const buf = fs.readFileSync(file);
  if (buf.length < 24 || buf.toString("ascii", 1, 4) !== "PNG") {
    throw new Error("not a PNG: " + file);
  }
  return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20), bytes: buf.length };
}

function assertPng(file, width, height) {
  const full = path.join(IMG_DIR, file);
  const size = pngSize(full);
  assert.equal(size.width, width, file + " width");
  assert.equal(size.height, height, file + " height");
  const detail = file + " (" + size.width + "x" + size.height + ", " + Math.round(size.bytes / 1024) + " KB)";
  S.shots.push(detail);
  return detail;
}

async function shot(page, file, { settleMs = 450, animations = "disabled" } = {}) {
  await settle(page, settleMs);
  const out = path.join(IMG_DIR, file);
  await page.screenshot({ path: out, animations });
  S.captured.push(file);
  return out;
}

/* ------------------------------------------------------------------ */
/* Player Phone Pass helpers: My Match | Standings, zero admin links  */
/* ------------------------------------------------------------------ */

/**
 * The player pass is strictly player-only: no link to the organizer desk
 * ("/" or "/t/:id") and no admin/organizer destination at all. Only the
 * brand/footer links (/join, /privacy) are allowed.
 */
async function assertPhonePassNoAdminLinks(scope, label) {
  const anchors = await scope.locator("a[href]").evaluateAll((nodes) =>
    nodes.map((node) => ({
      href: node.getAttribute("href") ?? "",
      name: (node.textContent ?? "").replace(/\s+/g, " ").trim(),
    })),
  );
  assert.ok(anchors.length > 0, label + ": expected the pass brand/footer links to be present");
  for (const { href, name } of anchors) {
    assert.notEqual(href, "/", label + ": player pass must not link to the organizer desk '/'");
    assert.ok(
      !/^\/t\/[^/]+\/?$/.test(href),
      label + ": player pass must not link to the bracket page /t/:id (found " + href + ")",
    );
    assert.ok(
      !/\/admin(\/|$)/.test(href),
      label + ": player pass must not link to an admin route (found " + href + ")",
    );
    assert.ok(
      href === "/join" || href === "/privacy" || href.endsWith("/join"),
      label + ": player pass links are limited to /join and /privacy (found " + href + ")",
    );
    assert.ok(
      !/admin|organizer/i.test(name),
      label + ": player pass must not show an Admin/Organizer link (found " + JSON.stringify(name) + ")",
    );
  }
  return anchors;
}

async function clickPassTab(scope, tab, label) {
  const button = scope.locator('[data-testid="pass-tab-' + tab + '"]');
  await button.waitFor({ state: "visible", timeout: 10000 });
  await button.click();
  await waitFor(async () => (await button.getAttribute("aria-selected")) === "true", {
    timeout: 10000,
    label: label + ": pass tab " + tab + " to become selected",
  });
  const panel = scope.locator('[data-testid="pass-panel-' + tab + '"]');
  await panel.waitFor({ state: "visible", timeout: 10000 });
  return panel;
}

/**
 * Click the Standings tab, confirm the live standings table renders with the
 * player's own row + YOU badge + rank chip, then switch back to My Match.
 */
async function assertLivePassStandings(scope, tournamentId, playerName, label) {
  const snapshot = (await publicSnapshot(S.organizer, tournamentId)).body.snapshot;
  const expectedRows = snapshot.standings.length;
  assert.ok(expectedRows > 0, label + ": API standings must be populated");
  const panel = await clickPassTab(scope, "standings", label);
  const table = panel.locator('[data-testid="pass-standings"]');
  await table.waitFor({ state: "visible", timeout: 10000 });
  await waitFor(
    async () => (await table.locator("tbody tr.pass-standings__row").count()) === expectedRows,
    { timeout: 10000, label: label + ": live standings to show " + expectedRows + " rows" },
  );
  const meRows = table.locator("tbody tr.pass-standings__row.is-me");
  assert.equal(await meRows.count(), 1, label + ": exactly one YOU row in the live standings");
  assert.equal(await meRows.first().getAttribute("data-me"), "true", label + ": YOU row data-me");
  const meText = normalizeText(await meRows.first().textContent());
  assert.ok(meText.includes(playerName), label + ": YOU row should be " + playerName + ", got " + meText);
  assert.ok(meText.includes("YOU"), label + ": YOU row should carry the YOU badge, got " + meText);
  await waitForText(meRows.locator(".pass-you-pill"), "YOU", { exact: true, label: label + ": YOU badge" });
  const rankLocator = scope.locator('[data-testid="pass-tab-standings"] [data-testid="pass-tab-rank"]');
  await waitForText(rankLocator, /^#\d+$/, { label: label + ": standings tab rank chip" });
  const rank = await textOf(rankLocator);
  await clickPassTab(scope, "match", label);
  return { rows: expectedRows, rank };
}

/* ------------------------------------------------------------------ */
/* Stage 1 - standalone demo binary boot                              */
/* ------------------------------------------------------------------ */

async function stage1Boot() {
  assert.ok(
    fs.existsSync(BINARY),
    "release binary not found: " + BINARY + " (run cargo build --release --bin homebracket first)",
  );
  if (CAPTURE) fs.mkdirSync(IMG_DIR, { recursive: true });

  S.tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "homebracket-demo-e2e-"));
  S.port = await freePort();
  S.base = "http://127.0.0.1:" + S.port;

  const env = stripDemoEnv();
  assert.equal(env.HB_WEB_DIST, undefined, "HB_WEB_DIST must be unset so the embedded shell is proven");
  assert.equal(env.HB_DEMO_MODE, undefined, "demo mode must come from the --demo flag, not the env");
  assert.equal(env.HB_ADMIN_PASSCODE, undefined, "no user passcode for the default demo run");

  S.child = spawn(BINARY, ["--demo", "--addr", "127.0.0.1:" + S.port], {
    cwd: os.tmpdir(), // arbitrary folder: no web/dist relative to cwd
    env,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  S.childExited = false;
  S.childExit = new Promise((resolve) => {
    S.child.once("exit", (code, signal) => {
      S.childExited = true;
      resolve({ code, signal });
    });
  });
  const remember = (chunk) => {
    S.serverLog.push(String(chunk));
    if (S.serverLog.length > 400) S.serverLog.splice(0, S.serverLog.length - 400);
  };
  S.child.stdout.setEncoding("utf8");
  S.child.stderr.setEncoding("utf8");
  S.child.stdout.on("data", remember);
  S.child.stderr.on("data", remember);

  const health = await waitFor(
    async () => {
      if (S.childExited) {
        throw new Error(
          "homebracket.exe exited early (code " +
            S.child.exitCode +
            ", signal " +
            S.child.signalCode +
            "): " +
            S.serverLog.join("").slice(-2000),
        );
      }
      try {
        const response = await fetch(S.base + "/api/health", { headers: { Accept: "application/json" } });
        if (response.status !== 200) return null;
        return await response.json();
      } catch {
        return null;
      }
    },
    { timeout: 30000, label: "GET /api/health to return 200" },
  );
  assert.equal(health.status, "OK", "health.status");
  assert.equal(health.schema_version, 1, "health.schema_version");

  // Demo mode advertises itself only through the response header; CSP allows
  // the same-origin Live Phone Preview iframe (frame-ancestors 'self').
  const configResponse = await fetch(S.base + "/api/config", { headers: { Accept: "application/json" } });
  assert.equal(configResponse.status, 200, "GET /api/config");
  assert.equal(configResponse.headers.get("x-homebracket-demo"), "1", "X-HomeBracket-Demo: 1");
  const csp = configResponse.headers.get("content-security-policy") ?? "";
  assert.ok(csp.includes("frame-ancestors 'self'"), "demo CSP must allow same-origin iframes: " + csp);
  assert.equal(configResponse.headers.get("x-frame-options"), "SAMEORIGIN", "X-Frame-Options in demo mode");

  // Embedded shell served from the binary itself, with cwd=os.tmpdir().
  const shell = await fetch(S.base + "/", { headers: { Accept: "text/html" } });
  assert.equal(shell.status, 200, "GET / static shell");
  assert.match(shell.headers.get("content-type") ?? "", /^text\/html\b/, "shell content-type");
  const shellHtml = await shell.text();
  assert.match(shellHtml, /<div id="root">/, "embedded index.html mounts the SPA root");
  assert.ok(
    !/pointing --web-dist|HomeBracket API is running\. Build the web shell/.test(shellHtml),
    "binary must serve the embedded full UI, not the builtin fallback shell",
  );

  // Ephemeral in-memory SQLite proof + the default demo passcode log line.
  await waitFor(() => S.serverLog.join("").includes("Demo Mode: ephemeral in-memory DB"), {
    timeout: 8000,
    label: "server log to prove the ephemeral in-memory demo DB",
  });
  await waitFor(() => S.serverLog.join("").includes("DEMO MODE URLs:"), {
    timeout: 8000,
    label: "DEMO MODE URLs log line",
  });
  const log = S.serverLog.join("");
  assert.ok(log.includes("(passcode: " + DEMO_PASSCODE + ")"), "default demo passcode is logged when HB_ADMIN_PASSCODE is unset");
  assert.ok(log.includes("HOME BRACKET DEMO MODE"), "demo banner log line");

  return (
    "pid " +
    S.child.pid +
    " on " +
    S.base +
    ", cwd=os.tmpdir(), no HB_WEB_DIST, --demo ephemeral in-memory SQLite, embedded shell served"
  );
}

/* ------------------------------------------------------------------ */
/* Stage 2 - user-supplied passcode is never logged                   */
/* ------------------------------------------------------------------ */

async function stage2PasscodeLogHygiene() {
  const port = await freePort();
  const base = "http://127.0.0.1:" + port;
  const secret = "user-typed-secret-passcode-2026";
  const env = stripDemoEnv();
  env.HB_ADMIN_PASSCODE = secret;
  const child = spawn(BINARY, ["--demo", "--addr", "127.0.0.1:" + port], {
    cwd: os.tmpdir(),
    env,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });
  const logChunks = [];
  let exited = false;
  const exitPromise = new Promise((resolve) => {
    child.once("exit", (code, signal) => {
      exited = true;
      resolve({ code, signal });
    });
  });
  const remember = (chunk) => logChunks.push(String(chunk));
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", remember);
  child.stderr.on("data", remember);
  try {
    await waitFor(
      async () => {
        if (exited) throw new Error("passcode-log child exited early: " + logChunks.join("").slice(-800));
        try {
          const response = await fetch(base + "/api/health", { headers: { Accept: "application/json" } });
          if (response.status !== 200) return null;
          return true;
        } catch {
          return null;
        }
      },
      { timeout: 20000, label: "passcode-log child health" },
    );
    await waitFor(() => logChunks.join("").includes("DEMO MODE URLs:"), {
      timeout: 8000,
      label: "DEMO MODE URLs log line with HB_ADMIN_PASSCODE",
    });
    await sleep(150);
    const log = logChunks.join("");
    assert.ok(!log.includes(secret), "HB_ADMIN_PASSCODE must NEVER be written to the server log");
    assert.ok(!log.includes(DEMO_PASSCODE), "demo passcode log must be suppressed when the user supplied a passcode");
    assert.ok(
      log.includes("passcode: from HB_ADMIN_PASSCODE"),
      "demo URL line should say the passcode came from HB_ADMIN_PASSCODE",
    );
  } finally {
    if (!exited) {
      child.kill();
      const exit = await Promise.race([exitPromise, sleep(5000).then(() => ({ timedOut: true }))]);
      if (exit.timedOut) {
        try {
          child.kill("SIGKILL");
        } catch {
          /* ignore */
        }
        await Promise.race([exitPromise, sleep(2000)]);
      }
    }
  }
  return "user-supplied HB_ADMIN_PASSCODE was not printed; log line said 'passcode: from HB_ADMIN_PASSCODE'";
}

/* ------------------------------------------------------------------ */
/* Stage 3 - auto-unlocked demo workspace + seeded events + matches   */
/* ------------------------------------------------------------------ */

async function rosterNames(page) {
  return (await page.locator(".lobby-player__name").allTextContents()).map(normalizeText);
}

async function selectRailEvent(page, id, name) {
  const button = page.locator('[data-testid="rail-event-' + id + '"]');
  await button.waitFor({ state: "visible", timeout: 15000 });
  await button.click();
  await waitFor(async () => (await button.getAttribute("aria-current")) === "true", {
    label: "rail event " + name + " to become selected",
  });
  await waitForText(page.locator(".app-topbar__title"), name, { exact: true });
}

async function stage3Workspace() {
  browser = await chromium.launch({ headless: true });
  assert.ok(browser.isConnected(), "Chromium should be connected");

  S.organizer = await makeContext("organizer-laptop", { viewport: { width: 1440, height: 900 } });
  S.page = await openPage(S.organizer, "organizer-laptop", S.base + "/");
  const page = S.page;

  await page.locator('[data-testid="app-workspace"]').waitFor({ state: "visible", timeout: 20000 });
  const banner = page.locator('[data-testid="demo-banner"]');
  await banner.waitFor({ state: "visible", timeout: 20000 });
  await waitForText(banner.locator(".demo-badge"), "DEMO MODE", { exact: true });
  assert.equal(await page.locator('[data-testid="app-workspace"]').getAttribute("data-demo-mode"), "true");

  // Zero-friction Demo Mode entry: already unlocked as the organizer, no passcode typed.
  await page.locator('[data-testid="organizer-active"]').waitFor({ state: "visible", timeout: 20000 });
  assert.equal(
    await page.locator('[data-testid="demo-enter-organizer"]').count(),
    0,
    "locked-only Enter Demo Organizer button must not show while the workspace is auto-unlocked",
  );

  // All 4 seeded events in the left rail under their lifecycle groups.
  S.ids = await eventIds(S.organizer);
  const liveSection = page.locator('section.rail-group[aria-labelledby="rail-live-title"]');
  const regSection = page.locator('section.rail-group[aria-labelledby="rail-registering-title"]');
  const pastSection = page.locator('section.rail-group[aria-labelledby="rail-past-title"]');
  await waitForText(page.locator("#rail-live-title"), "LIVE", { exact: true });
  await waitForText(page.locator("#rail-registering-title"), "REGISTERING", { exact: true });
  await waitForText(page.locator("#rail-past-title"), "PAST", { exact: true });
  await waitForText(liveSection, EVENT_NAMES.live);
  await waitForText(liveSection, EVENT_NAMES.knockout);
  await waitForText(liveSection, "8p · R1/3");
  await waitForText(regSection, EVENT_NAMES.lobby);
  await waitForText(pastSection, EVENT_NAMES.past);
  assert.equal(await liveSection.locator(".rail-event").count(), 2, "LIVE group should hold Holiday Knockout + Store Championship");
  assert.deepEqual(
    (await liveSection.locator(".rail-event__name").allTextContents()).map(normalizeText).sort(),
    [EVENT_NAMES.knockout, EVENT_NAMES.live].sort(),
    "LIVE group should list Holiday Knockout and Store Championship",
  );
  assert.equal(await regSection.locator(".rail-event").count(), 1, "REGISTERING group should hold only Friday Night Swiss");
  assert.equal(await pastSection.locator(".rail-event").count(), 1, "PAST group should hold only Summer Showdown");

  // Holiday Knockout: the 4th seeded event — 8-player LIVE Single Elimination
  // rendered as the pre-drawn symmetrical NCAA / DBZ Tenkaichi Arena bracket.
  await selectRailEvent(page, S.ids.knockout, EVENT_NAMES.knockout);
  const koSnapshot = (await publicSnapshot(S.organizer, S.ids.knockout)).body.snapshot;
  assert.equal(koSnapshot.tournament.name, EVENT_NAMES.knockout, "Holiday Knockout snapshot name");
  assert.equal(koSnapshot.tournament.format, "SINGLE_ELIMINATION", "Holiday Knockout format");
  assert.equal(koSnapshot.tournament.state, "IN_PROGRESS", "Holiday Knockout is LIVE");
  assert.equal(koSnapshot.tournament.current_round, 1, "Holiday Knockout is on Round 1");
  assert.equal(koSnapshot.participants.length, 8, "Holiday Knockout has 8 seeded players");
  const koActive = activeRoundOf(koSnapshot);
  assert.equal(koActive.number, 1, "Holiday Knockout active round");
  assert.equal(koActive.stage, "ELIMINATION", "Holiday Knockout elimination stage");
  assert.equal(koActive.matches.length, 4, "Holiday Knockout has 4 Quarterfinals");
  assert.deepEqual(
    koActive.matches.map((m) => m.status).sort(),
    ["CONFIRMED", "CONFIRMED", "OPEN", "PENDING_CONFIRM"],
    "Holiday Knockout Quarterfinal states",
  );
  // The engine pre-builds the WHOLE 8-player tree: 3 rounds = 4 QF + 2 SF + 1 Final.
  const koRounds = [...koSnapshot.rounds].sort((a, b) => a.number - b.number);
  assert.deepEqual(
    koRounds.map((round) => round.matches.length),
    [4, 2, 1],
    "Holiday Knockout pre-built tree must be 4 QF + 2 SF + 1 Final",
  );
  assert.deepEqual(
    koRounds.map((round) => round.status),
    ["ACTIVE", "SCHEDULED", "SCHEDULED"],
    "Holiday Knockout round statuses (QF live, SF + Final scheduled)",
  );
  assert.ok(
    koRounds[1].matches.every((m) => m.status === "SCHEDULED" && m.seats.length === 1),
    "both Semifinals are pre-drawn SCHEDULED with the two confirmed QF winners seated",
  );
  assert.equal(koRounds[2].matches.length, 1, "one Grand Final");
  assert.equal(koRounds[2].matches[0].status, "SCHEDULED", "Grand Final is pre-drawn SCHEDULED");
  assert.equal(koRounds[2].matches[0].seats.length, 0, "Grand Final seats are still TBD");

  const arena = page.locator(".bracket-canvas--arena");
  await arena.waitFor({ state: "visible", timeout: 15000 });
  assert.equal(
    await page.locator(".bracket-stage").getAttribute("data-layout-mode"),
    "arena",
    "Single Elimination must render in Arena layout mode",
  );

  // BLOCK A | ★ GRAND FINAL ★ | BLOCK B symmetrical banners.
  const badges = await arena.locator(".arena-block-badge").evaluateAll((nodes) =>
    nodes.map((node) => ({
      side: [...node.classList].find((name) => name.startsWith("arena-block-badge--")) ?? "",
      text: (node.textContent ?? "").replace(/\s+/g, " ").trim(),
    })),
  );
  assert.deepEqual(
    badges.map((badge) => badge.side).sort(),
    ["arena-block-badge--center", "arena-block-badge--left", "arena-block-badge--right"],
    "Arena should show exactly BLOCK A / GRAND FINAL / BLOCK B",
  );
  const badgeText = new Map(badges.map((badge) => [badge.side, badge.text]));
  assert.equal(badgeText.get("arena-block-badge--left"), "BLOCK A", "left wing banner");
  assert.ok(badgeText.get("arena-block-badge--center")?.includes("GRAND FINAL"), "center banner should read GRAND FINAL");
  assert.equal(badgeText.get("arena-block-badge--right"), "BLOCK B", "right wing banner");

  // 5 mirrored columns: QF (left/right), SF (left/right), Grand Final (center).
  const arenaHeaders = await arena.locator(".round-header").evaluateAll((nodes) =>
    nodes.map((node) => ({
      side: node.getAttribute("data-side"),
      title: (node.querySelector(".round-header__title")?.textContent ?? "").trim(),
      meta: (node.querySelector(".round-header__meta")?.textContent ?? "").replace(/\s+/g, " ").trim(),
    })),
  );
  const headerTitleCounts = {};
  for (const header of arenaHeaders) {
    headerTitleCounts[header.title] = (headerTitleCounts[header.title] ?? 0) + 1;
  }
  assert.deepEqual(
    headerTitleCounts,
    { QUARTERFINALS: 2, SEMIFINALS: 2, "GRAND FINAL": 1 },
    "Arena headers should be QUARTERFINALS x2, SEMIFINALS x2, GRAND FINAL x1",
  );
  assert.deepEqual(
    arenaHeaders.map((header) => header.side).sort(),
    ["center", "left", "left", "right", "right"],
    "Arena columns should mirror Block A / Grand Final / Block B",
  );
  assert.equal(
    arenaHeaders.filter((header) => header.meta.includes("2 MATCHES")).length,
    2,
    "both Quarterfinal columns should say 2 MATCHES",
  );
  assert.equal(
    arenaHeaders.filter((header) => header.meta.includes("1 MATCH")).length,
    3,
    "both Semifinal columns + the Grand Final column should say 1 MATCH",
  );
  assert.equal(
    arenaHeaders.filter((header) => /PROJ|UPCOMING/.test(header.meta)).length,
    0,
    "the seeded full tree is already in the snapshot, so no projected/upcoming placeholders are needed",
  );

  // All 7 elimination match cards pre-drawn upfront: 4 real QF + 2 SF + 1 Final.
  const arenaCards = arena.locator(".match-card");
  await waitFor(async () => (await arenaCards.count()) === 7, {
    timeout: 15000,
    label: "all 7 Holiday Knockout elimination match cards to render upfront",
  });
  assert.equal(
    await arena.locator(".arena-card-anchor").count(),
    7,
    "all 7 cards should be anchored in the Arena card layer",
  );
  assert.equal(
    await arena.locator(".match-card-projected, .match-card-projected[data-projected='true']").count(),
    0,
    "the pre-built 7-match tree needs no projected placeholder cards",
  );
  for (const [status, expected] of [
    ["CONFIRMED", 2],
    ["PENDING_CONFIRM", 1],
    ["OPEN", 1],
    ["SCHEDULED", 3],
  ]) {
    assert.equal(
      await arena.locator('.match-card[data-status="' + status + '"]').count(),
      expected,
      "Holiday Knockout should have " + expected + " " + status + " card(s)",
    );
  }
  // The 2 Semifinals carry the two confirmed QF winners (one seat each); the
  // Grand Final is the only still-unpaired TBD card.
  assert.equal(
    await arena.locator(".match-card--tbd").count(),
    1,
    "only the unpaired Grand Final should render the TBD waiting state",
  );
  assert.equal(
    await arena.locator('.match-card[data-status="SCHEDULED"] .match-card__seat').count(),
    2,
    "the pre-drawn Semifinal cards should seat the two QF winners",
  );

  // Orthogonal M-H-V-H SVG connectors: 4 into the Semifinals + 2 into the Grand Final.
  const elbows = await arena.locator(".bracket-connectors .bracket-elbow").evaluateAll((nodes) =>
    nodes.map((node) => ({ side: node.getAttribute("data-side") ?? "", d: node.getAttribute("d") ?? "" })),
  );
  assert.equal(elbows.length, 6, "Arena should draw 6 elbow connectors (4 SF + 2 Final)");
  assert.deepEqual(
    elbows.map((elbow) => elbow.side).sort(),
    ["center", "center", "left", "left", "right", "right"],
    "elbows should feed from both blocks into the Semifinals and Grand Final",
  );
  for (const elbow of elbows) {
    assert.match(
      elbow.d,
      /^M -?\d+(?:\.\d+)? -?\d+(?:\.\d+)? H -?\d+(?:\.\d+)? V -?\d+(?:\.\d+)? H -?\d+(?:\.\d+)?$/,
      "Arena connector should be an orthogonal M/H/V/H path, got " + elbow.d,
    );
  }

  let detail =
    "auto-unlocked organizer; 4 seeded events in LIVE(2)/REGISTERING(1)/PAST(1); Holiday Knockout Arena pre-draws 4 QF + 2 SF + 1 Final (7 cards, Block A | Grand Final | Block B, 6 orthogonal elbows); Store Championship renders all 5 match states; dispute inspector opened";
  if (CAPTURE) {
    await shot(page, "holiday-knockout-arena.png", { settleMs: 650 });
    detail += "; captured " + assertPng("holiday-knockout-arena.png", 1440, 900);
  }

  // Open Store Championship (LIVE, Round 2) from the rail.
  await selectRailEvent(page, S.ids.live, EVENT_NAMES.live);

  // LIVE Round 2 carries every match state: OPEN/LIVE, PENDING, DISPUTED, FINAL, BYE.
  const expectedStates = [
    ["OPEN", "LIVE", "IN PLAY"],
    ["PENDING_CONFIRM", "PENDING", "1/2 CONFIRMED"],
    ["DISPUTED", "DISPUTED", "MISMATCH"],
    ["CONFIRMED", "FINAL", "FINAL"],
    ["BYE", "BYE", "AUTO WIN"],
  ];
  for (const [status, headerTag, stripText] of expectedStates) {
    const card = page.locator('.match-card[data-status="' + status + '"]').first();
    await card.waitFor({ state: "visible", timeout: 15000 });
    await waitForText(card.locator(".match-card__header"), headerTag);
    await waitForText(card.locator(".match-card__strip"), stripText);
  }

  // API cross-check: the active Round 2 has exactly one of each match state.
  const snap = (await publicSnapshot(S.organizer, S.ids.live)).body.snapshot;
  assert.equal(snap.tournament.state, "IN_PROGRESS", "Store Championship state");
  assert.equal(snap.tournament.current_round, 2, "Store Championship current round");
  const activeRound = snap.rounds.find((r) => r.status === "ACTIVE");
  assert.ok(activeRound && activeRound.number === 2, "Round 2 must be ACTIVE");
  assert.equal(activeRound.matches.length, 5, "Round 2 should have 4 pairings + 1 BYE");
  const statuses = activeRound.matches.map((m) => m.status).sort();
  assert.deepEqual(statuses, ["BYE", "CONFIRMED", "DISPUTED", "OPEN", "PENDING_CONFIRM"]);

  // ! 1 DISPUTE — REVIEW opens the Match Inspector on the disputed match.
  const jump = page.locator(".dispute-jump");
  await waitForText(jump, "1 DISPUTE — REVIEW");
  await jump.click();
  const inspector = page.locator('[data-testid="match-inspector"]');
  await inspector.waitFor({ state: "visible", timeout: 10000 });
  await waitForText(inspector.locator(".pill--disputed"), "DISPUTED", { exact: true });
  await waitForText(inspector.locator(".dispute-banner"), "Result mismatch — pick the winner.");
  assert.equal(await inspector.locator(".inspector__seat").count(), 2, "Match Inspector seats");
  await waitForText(inspector.locator(".inspector__head"), "Match Inspector");

  if (CAPTURE) {
    await shot(page, "live-bracket-inspector.png", { settleMs: 550 });
    detail += "; captured " + assertPng("live-bracket-inspector.png", 1440, 900);
  }
  return detail;
}

/* ------------------------------------------------------------------ */
/* Stage 4 - Dark Tavern display capture                              */
/* ------------------------------------------------------------------ */

async function stage4DarkTavernDisplay() {
  if (!CAPTURE) return "skipped (--capture not passed)";
  const tv = await makeContext("cast-tv-display", { viewport: { width: 1440, height: 900 } });
  try {
    const tvPage = await openPage(
      tv,
      "cast-tv-display",
      S.base + "/t/" + encodeURIComponent(S.ids.live) + "/display",
    );
    await tvPage.locator('.bracket-stage[data-cast="true"]').waitFor({ state: "visible", timeout: 20000 });
    await tvPage.locator('.bracket-stage[data-conn-state="live"]').waitFor({ state: "visible", timeout: 20000 });
    await tvPage.locator(".match-card").first().waitFor({ state: "visible", timeout: 15000 });
    await waitForText(tvPage.locator(".round-header__title").first(), "ROUND 1", { exact: true });
    assert.equal(
      await tvPage.locator('.match-card[data-status="DISPUTED"]').count() > 0,
      true,
      "display should show the disputed Round 2 card",
    );
    assert.equal(await tvPage.locator("#backplate-select").count(), 0, "cast view hides the backplate chrome");

    // Cast views hide the selector; BracketStage cycles backplates with [ and ].
    // Focus an in-stage control so the keydown bubbles through the stage handler.
    await tvPage.locator(".match-card__overlay").first().focus();
    await tvPage.keyboard.press("]");
    await tvPage.locator('.bracket-stage[data-backplate="02-spiderverse-tavern"]').waitFor({
      state: "visible",
      timeout: 5000,
    });
    assert.equal(
      await tvPage.locator(".bracket-stage").getAttribute("data-backplate"),
      "02-spiderverse-tavern",
      "display backplate should be Dark Tavern (02-spiderverse-tavern)",
    );
    await shot(tvPage, "dark-tavern-tv.png", { settleMs: 550 });
    return "cast display /t/:id/display switched via ] to 02-spiderverse-tavern; captured " + assertPng("dark-tavern-tv.png", 1440, 900);
  } finally {
    // Verify 0 browser storage while the cast-tv-display context is still open,
    // then mark it verified so globalInvariants does not read a closed context.
    try {
      await assertNoBrowserStorage(tv, "cast-tv-display");
      markStorageVerified(tv);
    } finally {
      await tv.close();
    }
  }
}

/* ------------------------------------------------------------------ */
/* Stage 5 - Lobby check-in, walk-in, live phone preview              */
/* ------------------------------------------------------------------ */

async function stage5Lobby() {
  const page = S.page;
  await selectRailEvent(page, S.ids.lobby, EVENT_NAMES.lobby);
  await page.locator(".lobby-stage").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(page.locator(".lobby-join__headline"), "SCAN TO JOIN", { exact: true });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 5", { exact: true });
  await waitFor(async () => (await rosterNames(page)).length === 5, {
    label: "5 seeded lobby players to render",
  });
  const seededNames = (await rosterNames(page)).slice().sort();
  assert.deepEqual(seededNames, LOBBY_PLAYERS.slice().sort(), "seeded lobby roster");
  assert.equal(await page.locator(".lobby-player .lobby-player__status").first().textContent(), "IN");

  if (CAPTURE) {
    await shot(page, "lobby-checkin.png", { settleMs: 650 });
    assertPng("lobby-checkin.png", 1440, 900);
  }

  // + Simulate Walk-In mints a real participant that pops in live on the wall.
  await page.locator('[data-testid="demo-walk-in"]').click();
  await waitFor(async () => (await rosterNames(page)).includes(WALK_IN_PLAYER), {
    timeout: 15000,
    label: "Kofi to appear on the Lobby Check-In wall",
  });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 6", { exact: true });
  const sixNames = (await rosterNames(page)).slice().sort();
  assert.deepEqual(
    sixNames,
    LOBBY_PLAYERS.concat([WALK_IN_PLAYER]).sort(),
    "walk-in adds exactly the 6th player Kofi",
  );
  const lobbySnap = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  assert.equal(lobbySnap.participants.length, 6, "API roster after walk-in");
  assert.ok(
    lobbySnap.participants.some((p) => p.display_name === WALK_IN_PLAYER),
    "Kofi present at the API level",
  );

  // Live Phone Preview: a real 390x844 iframe on /t/<lobby>/join, auto-picked Maya.
  await page.locator('[data-testid="demo-phone-toggle"]').click();
  const drawer = page.locator('[data-testid="demo-phone-drawer"]');
  await drawer.waitFor({ state: "visible", timeout: 10000 });
  await waitForText(drawer.locator(".demo-phone-title"), "LIVE PHONE · 390×844", { exact: true });
  const iframe = page.locator('iframe[title="Live player phone preview"]');
  await iframe.waitFor({ state: "visible", timeout: 10000 });
  assert.equal(await iframe.getAttribute("width"), "390");
  assert.equal(await iframe.getAttribute("height"), "844");
  assert.equal(await iframe.getAttribute("src"), "/t/" + S.ids.lobby + "/join");
  assert.equal(
    await page.locator('[data-testid="demo-phone-toggle"]').getAttribute("aria-pressed"),
    "true",
  );

  const maya = lobbySnap.participants.find((p) => p.display_name === "Maya");
  assert.ok(maya, "Maya participant");
  const select = drawer.locator('select[aria-label="Demo phone player"]');
  await waitFor(async () => (await select.inputValue()) === maya.id, {
    label: "phone preview to auto-select Maya",
  });
  const frame = page.frameLocator('iframe[title="Live player phone preview"]');
  await frame.locator(".pass-name").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(frame.locator(".pass-name"), "Maya", { exact: true });
  await waitForText(frame.locator(".pass-card .stamp"), "CHECKED IN", { exact: true });
  await frame.locator(".pass-masthead .pill--live").waitFor({ state: "visible", timeout: 15000 });
  assert.ok(
    (await S.organizer.cookies()).some((cookie) => cookie.name === PLAYER_COOKIE_PREFIX + S.ids.lobby),
    "demo phone session cookie hb_p_<lobby> must exist",
  );
  S.maya = maya;

  // Upgraded player-only Phone Pass: My Match | Standings tabs, zero admin links.
  const frameTabs = frame.locator('[role="tablist"][aria-label="Player pass views"]');
  await frameTabs.waitFor({ state: "visible", timeout: 10000 });
  assert.equal(
    await frame.locator('[data-testid="pass-tab-match"]').getAttribute("aria-selected"),
    "true",
    "phone pass defaults to My Match",
  );
  assert.equal(
    await frame.locator('[data-testid="pass-tab-standings"]').getAttribute("aria-selected"),
    "false",
    "Standings tab starts unselected",
  );
  await assertPhonePassNoAdminLinks(frame, "Live Phone Preview iframe (lobby)");
  await clickPassTab(frame, "standings", "lobby phone pass");
  await waitForText(frame.locator(".pass-standings-card .surface-title"), "Standings", { exact: true });
  await clickPassTab(frame, "match", "lobby phone pass");
  await waitForText(frame.locator(".pass-card .stamp"), "CHECKED IN", { exact: true });
  assert.equal(
    await frame.locator('[data-testid="pass-tab-match"]').getAttribute("aria-selected"),
    "true",
    "My Match tab re-selected after Standings",
  );

  const returnDetail =
    "5 seeded players; + Simulate Walk-In added Kofi (6 total); Live Phone Preview iframe 390x844 src /t/" +
    S.ids.lobby +
    "/join shows Maya CHECKED IN; two-tab My Match | Standings pass toggles cleanly with zero '/' or '/t/:id' admin links";
  return CAPTURE ? returnDetail + "; captured " + S.shots[S.shots.length - 1] : returnDetail;
}

/* ------------------------------------------------------------------ */
/* Stage 6 - Shuffle, live phone notification, I WON -> PENDING       */
/* ------------------------------------------------------------------ */

function activeRoundOf(snapshot) {
  const round = snapshot.rounds.find((r) => r.status === "ACTIVE");
  assert.ok(round, "an ACTIVE round must exist");
  return round;
}

function matchForParticipant(snapshot, participantId) {
  const round = activeRoundOf(snapshot);
  return round.matches.find((m) => (m.seats ?? []).some((s) => s.participant_id === participantId));
}

async function stage6ShuffleAndPhone() {
  const page = S.page;
  const frame = page.frameLocator('iframe[title="Live player phone preview"]');

  // In capture mode open a clean 390x844 phone tab in the SAME context so it
  // carries Maya's real hb_p_<lobby> cookie and observes the LOBBY -> LIVE SSE
  // transition (the in-app notification fires on that transition).
  if (CAPTURE) {
    S.phone = await S.organizer.newPage();
    await S.phone.setViewportSize({ width: 390, height: 844 });
    await S.phone.goto(S.base + "/t/" + encodeURIComponent(S.ids.lobby) + "/join", {
      waitUntil: "domcontentloaded",
    });
    await S.phone.locator(".pass-name").waitFor({ state: "visible", timeout: 15000 });
    await waitForText(S.phone.locator(".pass-name"), "Maya", { exact: true });
    await waitForText(S.phone.locator(".pass-card .stamp"), "CHECKED IN", { exact: true });
  }

  const before = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  assert.equal(before.tournament.state, "LOBBY", "Friday Night Swiss must start in LOBBY");

  // SHUFFLE & START ROUND 1
  const startButton = page.locator(".lobby-join__cta .lobby-start");
  await startButton.waitFor({ state: "visible", timeout: 10000 });
  assert.equal(await startButton.isEnabled(), true, "SHUFFLE & START ROUND 1 must be enabled");
  await startButton.click();

  await waitFor(
    async () => {
      const snap = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
      return snap.tournament.state === "IN_PROGRESS" && snap.tournament.current_round === 1;
    },
    { timeout: 15000, label: "Friday Night Swiss to start Round 1" },
  );
  await waitFor(async () => (await page.locator(".lobby-stage").count()) === 0, {
    label: "lobby stage to give way to the bracket",
  });
  await waitFor(async () => (await page.locator('.match-card[data-status="OPEN"]').count()) === 3, {
    timeout: 15000,
    label: "3 OPEN Round 1 match cards for the 6-player lobby",
  });
  await waitForText(page.locator(".round-header__title").first(), "ROUND 1", { exact: true });
  await waitForText(page.locator(".round-header__meta").first(), "LIVE");

  // Phone notification arrives live over SSE inside the 390x844 iframe.
  await frame.locator(".match-notice").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(frame.locator(".match-notice__title"), "ROUND 1 IS LIVE!", { exact: true });
  await waitForText(frame.locator(".match-notice__body"), "Head to Table #");
  await waitForText(frame.locator(".pass-hero-label"), "YOUR TABLE", { exact: true });
  const tableText = normalizeText(await frame.locator(".hero-table-number").textContent());
  // The markup carries an sr-only "Table " prefix before the visible "#<n>".
  assert.match(tableText, /^Table #\d+$/, "phone pass should show Table #<n>, got " + JSON.stringify(tableText));
  const phoneTable = Number(tableText.match(/#(\d+)/)[1]);
  const opponent = normalizeText(await frame.locator(".opponent-name").textContent());
  assert.ok(opponent.length > 0, "opponent name must be shown");
  const iWonFrame = frame.getByRole("button", { name: "I WON", exact: true });
  await iWonFrame.waitFor({ state: "visible", timeout: 10000 });
  assert.equal(await iWonFrame.isEnabled(), true, "I WON should be tappable on an OPEN match");

  const round1Snap = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  const mayaMatch = matchForParticipant(round1Snap, S.maya.id);
  assert.ok(mayaMatch, "Maya should have a Round 1 match");
  assert.equal(mayaMatch.status, "OPEN", "Maya's Round 1 match must be OPEN");
  assert.equal(mayaMatch.table_number, phoneTable, "phone #table should match Maya's API match table");

  // My Match | Standings tabs: live standings table + YOU badge, then back to My Match.
  await assertPhonePassNoAdminLinks(frame, "Live Phone Preview iframe (Round 1 live)");
  const phoneStandings = await assertLivePassStandings(frame, S.ids.lobby, "Maya", "Live Phone Preview iframe");
  await frame.locator(".match-notice").waitFor({ state: "visible", timeout: 10000 });
  await waitForText(frame.locator(".match-notice__title"), "ROUND 1 IS LIVE!", { exact: true });
  await waitForText(frame.locator(".pass-hero-label"), "YOUR TABLE", { exact: true });
  assert.equal(await iWonFrame.isEnabled(), true, "I WON stays tappable after returning to My Match");

  let detail =
    "Round 1 started; phone iframe showed ROUND 1 IS LIVE! over SSE, YOUR TABLE #" +
    phoneTable +
    " vs " +
    opponent +
    " with I WON; My Match | Standings tabs worked (live standings " +
    phoneStandings.rows +
    " rows, YOU badge, rank " +
    phoneStandings.rank +
    "), zero '/' or '/t/:id' links";

  if (CAPTURE) {
    // Clean 390x844 page: same SSE notification with the full-height pass below it.
    await S.phone.locator(".match-notice").waitFor({ state: "visible", timeout: 15000 });
    await waitForText(S.phone.locator(".match-notice__title"), "ROUND 1 IS LIVE!", { exact: true });
    await waitForText(S.phone.locator(".pass-hero-label"), "YOUR TABLE", { exact: true });
    await waitForText(S.phone.locator(".hero-table-number"), "#" + phoneTable);
    assert.equal(
      await S.phone.locator(".dual-confirm").getByRole("button", { name: "I WON", exact: true }).isEnabled(),
      true,
      "clean phone page I WON enabled",
    );
    // The clean phone page carries the same two-tab pass with zero admin links;
    // check Standings + YOU badge, then return to My Match for the capture.
    await assertPhonePassNoAdminLinks(S.phone, "clean 390x844 phone page");
    const cleanPhoneStandings = await assertLivePassStandings(S.phone, S.ids.lobby, "Maya", "clean 390x844 phone page");
    await S.phone.locator(".match-notice").waitFor({ state: "visible", timeout: 10000 });
    await waitForText(S.phone.locator(".match-notice__title"), "ROUND 1 IS LIVE!", { exact: true });
    await waitForText(S.phone.locator(".pass-hero-label"), "YOUR TABLE", { exact: true });
    assert.equal(
      await S.phone.locator('[data-testid="pass-tab-match"]').getAttribute("aria-selected"),
      "true",
      "clean phone page back on My Match for the notification capture",
    );
    await shot(S.phone, "mobile-pass-notification.png", { settleMs: 550 });
    assertPng("mobile-pass-notification.png", 390, 844);
    detail +=
      "; clean phone page tabs verified (standings rank " +
      cleanPhoneStandings.rank +
      "); captured " +
      S.shots[S.shots.length - 1];
  }

  // Tap I WON inside the phone iframe: the laptop bracket card flips live.
  const laptopCard = page.locator('.match-card[data-match-id="' + mayaMatch.id + '"]');
  await laptopCard.waitFor({ state: "visible", timeout: 10000 });
  assert.equal(await laptopCard.getAttribute("data-status"), "OPEN", "laptop card starts OPEN");
  await page.evaluate(() => {
    window.__HB_DEMO_E2E_ALIVE__ = "alive-since-shuffle";
  });
  await iWonFrame.click();
  await waitFor(async () => (await laptopCard.getAttribute("data-status")) === "PENDING_CONFIRM", {
    timeout: 15000,
    label: "laptop bracket card to flip to PENDING live after phone I WON",
  });
  await waitForText(laptopCard.locator(".match-card__header"), "PENDING");
  await waitForText(laptopCard.locator(".match-card__strip"), "1/2 CONFIRMED", { exact: true });
  assert.equal(
    await page.evaluate(() => window.__HB_DEMO_E2E_ALIVE__),
    "alive-since-shuffle",
    "laptop page must update via SSE without reloading",
  );
  await waitForText(frame.locator(".pass-wait"), "to confirm (1/2)");
  assert.equal(await iWonFrame.isDisabled(), true, "I WON disables after the first report");

  // API cross-check (also used by the capture walkthrough).
  const afterIwon = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  const mayaAfter = matchForParticipant(afterIwon, S.maya.id);
  assert.equal(mayaAfter.status, "PENDING_CONFIRM", "API match status after I WON");
  assert.equal(mayaAfter.submission_count, 1, "API submission count after I WON");
  assert.equal(mayaAfter.winner_id, null, "winner is only settled once the second report confirms");
  assert.equal(
    await page.locator('.match-card[data-match-id="' + mayaMatch.id + '"]').getAttribute("data-status"),
    "PENDING_CONFIRM",
  );

  detail += "; tapped I WON -> laptop card flipped PENDING / 1/2 CONFIRMED without reload";
  return detail;
}

/* ------------------------------------------------------------------ */
/* Stage 7 - Simulate Player Reports + dispute override to FINAL      */
/* ------------------------------------------------------------------ */

async function closePhonePreviewAndTab() {
  const page = S.page;
  const drawer = page.locator('[data-testid="demo-phone-drawer"]');
  if ((await drawer.count()) > 0) {
    const close = page.getByRole("button", { name: "Close phone preview", exact: true });
    if ((await close.count()) > 0) await close.click();
    await drawer.waitFor({ state: "detached", timeout: 5000 }).catch(() => {});
  }
  if (S.phone) {
    await S.phone.close().catch(() => {});
    S.phone = null;
  }
}

async function stage7SimulateAndOverride() {
  const page = S.page;
  await closePhonePreviewAndTab();

  await selectRailEvent(page, S.ids.live, EVENT_NAMES.live);
  await page.locator('.match-card[data-status="DISPUTED"]').first().waitFor({ state: "visible", timeout: 15000 });

  const before = (await publicSnapshot(S.organizer, S.ids.live)).body.snapshot;
  const beforeRev = before.tournament.revision;
  const activeBefore = activeRoundOf(before);
  const openMatch = activeBefore.matches.find((m) => m.status === "OPEN" && m.seats.length === 2);
  const pendingMatch = activeBefore.matches.find((m) => m.status === "PENDING_CONFIRM" && m.seats.length === 2);
  const disputedMatch = activeBefore.matches.find((m) => m.status === "DISPUTED");
  assert.ok(openMatch && pendingMatch && disputedMatch, "Store Championship Round 2 needs OPEN + PENDING + DISPUTED matches");

  // Simulate Player Reports: first report on OPEN, confirmation on PENDING, 1 dispute stays.
  await page.locator('[data-testid="demo-sim-reports"]').click();
  await waitForText(page.locator(".app-toast"), "Player reports simulated", { timeout: 10000 });
  let after = null;
  await waitFor(
    async () => {
      after = (await publicSnapshot(S.organizer, S.ids.live)).body.snapshot;
      return after.tournament.revision > beforeRev;
    },
    { timeout: 15000, label: "revision to increase after Simulate Player Reports" },
  );
  const activeAfter = activeRoundOf(after);
  assert.equal(
    activeAfter.matches.find((m) => m.id === openMatch.id).status,
    "PENDING_CONFIRM",
    "simulated report should flip OPEN -> PENDING_CONFIRM",
  );
  assert.equal(
    activeAfter.matches.find((m) => m.id === pendingMatch.id).status,
    "CONFIRMED",
    "simulated confirmation should flip PENDING_CONFIRM -> CONFIRMED",
  );
  const openCard = page.locator('.match-card[data-match-id="' + openMatch.id + '"]');
  await waitFor(async () => (await openCard.getAttribute("data-status")) === "PENDING_CONFIRM", {
    timeout: 10000,
    label: "DOM OPEN card -> PENDING after simulated report",
  });
  await waitForText(openCard.locator(".match-card__strip"), "1/2 CONFIRMED");
  const pendingCard = page.locator('.match-card[data-match-id="' + pendingMatch.id + '"]');
  await waitFor(async () => (await pendingCard.getAttribute("data-status")) === "CONFIRMED", {
    timeout: 10000,
    label: "DOM pending card -> CONFIRMED after simulated confirmation",
  });
  await waitForText(pendingCard.locator(".match-card__strip"), "FINAL");

  // Exactly one dispute remains and the jump opens its Match Inspector.
  const jump = page.locator(".dispute-jump");
  await waitForText(jump, "1 DISPUTE — REVIEW");
  await jump.click();
  const inspector = page.locator('[data-testid="match-inspector"]');
  await inspector.waitFor({ state: "visible", timeout: 10000 });
  await waitForText(inspector.locator(".pill--disputed"), "DISPUTED", { exact: true });
  await waitForText(inspector.locator(".dispute-banner"), "Result mismatch — pick the winner.");

  // Pick a winner, type the required reason, click OVERRIDE RESULT.
  const winnerSelect = inspector.locator("#inspector-winner");
  await winnerSelect.waitFor({ state: "visible", timeout: 10000 });
  const optionValues = await winnerSelect.locator("option").evaluateAll((options) => options.map((o) => o.value));
  const winnerId = optionValues.find((value) => value && value.length > 0);
  assert.ok(winnerId, "winner dropdown should list both players");
  await winnerSelect.selectOption(winnerId);
  const reasonInput = inspector.locator("#inspector-reason");
  await reasonInput.fill("Verified at table");
  const overrideButton = inspector.getByRole("button", { name: "Override Result", exact: true });
  assert.equal(await overrideButton.isEnabled(), true, "Override Result enables with winner + reason");
  await overrideButton.click();

  await waitForText(
    page.locator(".app-toast"),
    "Match result overridden — reason recorded in the audit log.",
    { timeout: 10000 },
  );
  await waitFor(
    async () => (await textOf(inspector.locator(".chip-row .pill").first())) === "CONFIRMED",
    { timeout: 15000, label: "inspector to show CONFIRMED after the override" },
  );
  await inspector.locator(".inspector__seat.is-winner").waitFor({ state: "visible", timeout: 10000 });
  const resolvedCard = page.locator('.match-card[data-match-id="' + disputedMatch.id + '"]');
  await waitFor(async () => (await resolvedCard.getAttribute("data-status")) === "CONFIRMED", {
    timeout: 15000,
    label: "disputed bracket card to resolve to CONFIRMED",
  });
  await waitForText(resolvedCard.locator(".match-card__strip"), "FINAL");
  await waitForText(resolvedCard.locator(".match-card__strip"), "SET BY ORGANIZER");
  await waitFor(async () => (await page.locator(".dispute-jump").count()) === 0, {
    label: "dispute jump to disappear after override",
  });

  const resolved = (await publicSnapshot(S.organizer, S.ids.live)).body.snapshot;
  const finalMatch = activeRoundOf(resolved).matches.find((m) => m.id === disputedMatch.id);
  assert.equal(finalMatch.status, "CONFIRMED", "API override status");
  assert.equal(finalMatch.winner_id, winnerId, "API override winner");
  assert.equal(finalMatch.resolved_by, "ADMIN_OVERRIDE", "API resolved_by ADMIN_OVERRIDE");

  // Close the inspector so the reset below starts from a clean panel.
  await inspector.getByRole("button", { name: "Close", exact: true }).click();
  await inspector.waitFor({ state: "detached", timeout: 5000 }).catch(() => {});

  const detail =
    "Simulate Player Reports bumped revision " +
    beforeRev +
    " -> " +
    after.tournament.revision +
    " (OPEN -> PENDING, PENDING -> FINAL); override " +
    '"Verified at table"' +
    " resolved the dispute to FINAL / SET BY ORGANIZER (WINNER " +
    winnerId +
    ")";
  return detail;
}

/* ------------------------------------------------------------------ */
/* Stage 8 - Reset Data returns to fresh seeded state                 */
/* ------------------------------------------------------------------ */

async function stage8Reset() {
  const page = S.page;
  const oldIds = { ...S.ids };

  // The reset API must reissue all four seeded ids, including knockout_id.
  const resetResponsePromise = page.waitForResponse(
    (response) => response.url().endsWith("/api/demo/reset") && response.request().method() === "POST",
    { timeout: 15000 },
  );
  await page.locator('[data-testid="demo-reset-btn"]').click();
  const resetResponse = await resetResponsePromise;
  assert.equal(resetResponse.status(), 200, "POST /api/demo/reset should return 200");
  const resetBody = await resetResponse.json();
  assert.equal(resetBody.ok, true, "Reset Demo response ok");
  assert.ok(
    typeof resetBody.knockout_id === "string" && resetBody.knockout_id.length > 0,
    "Reset Demo response must carry the 4th seeded knockout_id",
  );
  assert.notEqual(resetBody.knockout_id, oldIds.knockout, "Reset Demo must mint a fresh knockout_id");
  await waitForText(page.locator(".app-toast"), "Demo data reset — the seeded events are back.", {
    timeout: 15000,
  });

  let fresh = null;
  await waitFor(
    async () => {
      const list = await adminTournamentList(S.organizer);
      const byName = new Map(list.map((t) => [t.name, t]));
      for (const name of Object.values(EVENT_NAMES)) {
        if (!byName.has(name)) return false;
      }
      fresh = {
        lobby: byName.get(EVENT_NAMES.lobby).id,
        live: byName.get(EVENT_NAMES.live).id,
        past: byName.get(EVENT_NAMES.past).id,
        knockout: byName.get(EVENT_NAMES.knockout).id,
      };
      return (
        fresh.lobby !== oldIds.lobby &&
        fresh.live !== oldIds.live &&
        fresh.past !== oldIds.past &&
        fresh.knockout !== oldIds.knockout
      );
    },
    { timeout: 15000, label: "Reset Data to recreate the 4 seeded events with new ids" },
  );
  S.ids = fresh;
  const freshList = await adminTournamentList(S.organizer);
  assert.deepEqual(
    freshList.map((t) => t.name).sort(),
    Object.values(EVENT_NAMES).sort(),
    "Reset Data must restore exactly the 4 seeded events (including Holiday Knockout)",
  );
  assert.equal(fresh.lobby, resetBody.lobby_id, "fresh Friday Night Swiss id should match reset lobby_id");
  assert.equal(fresh.live, resetBody.live_id, "fresh Store Championship id should match reset live_id");
  assert.equal(fresh.past, resetBody.past_id, "fresh Summer Showdown id should match reset past_id");
  assert.equal(fresh.knockout, resetBody.knockout_id, "fresh Holiday Knockout id should match reset knockout_id");

  // Before reset we were on Store Championship (IN_PROGRESS) -> the handler re-selects the fresh live event.
  await waitForText(page.locator(".app-topbar__title"), EVENT_NAMES.live, { exact: true });

  const liveSection = page.locator('section.rail-group[aria-labelledby="rail-live-title"]');
  const regSection = page.locator('section.rail-group[aria-labelledby="rail-registering-title"]');
  const pastSection = page.locator('section.rail-group[aria-labelledby="rail-past-title"]');
  await waitForText(liveSection, EVENT_NAMES.live);
  await waitForText(liveSection, EVENT_NAMES.knockout);
  await waitForText(liveSection, "9p · R2/4");
  await waitForText(liveSection, "8p · R1/3");
  await waitForText(regSection, EVENT_NAMES.lobby);
  await waitForText(regSection, "5p · Open");
  await waitForText(pastSection, EVENT_NAMES.past);
  assert.equal(await liveSection.locator(".rail-event").count(), 2, "fresh LIVE group should hold Holiday Knockout + Store Championship");
  assert.equal(await regSection.locator(".rail-event").count(), 1);
  assert.equal(await pastSection.locator(".rail-event").count(), 1);

  // Fresh Store Championship: Round 2 with 1 dispute and all five states.
  await waitForText(page.locator(".dispute-jump"), "1 DISPUTE — REVIEW");
  for (const status of ["OPEN", "PENDING_CONFIRM", "DISPUTED", "CONFIRMED", "BYE"]) {
    await page.locator('.match-card[data-status="' + status + '"]').first().waitFor({
      state: "visible",
      timeout: 15000,
    });
  }
  const liveFresh = (await publicSnapshot(S.organizer, S.ids.live)).body.snapshot;
  assert.equal(liveFresh.tournament.state, "IN_PROGRESS");
  assert.equal(liveFresh.tournament.current_round, 2);
  assert.deepEqual(
    activeRoundOf(liveFresh).matches.map((m) => m.status).sort(),
    ["BYE", "CONFIRMED", "DISPUTED", "OPEN", "PENDING_CONFIRM"],
  );

  // Fresh Friday Night Swiss: REGISTERING with exactly the 5 original players.
  const lobbyFresh = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  assert.equal(lobbyFresh.tournament.state, "LOBBY", "fresh lobby state");
  assert.deepEqual(
    lobbyFresh.participants.map((p) => p.display_name).sort(),
    LOBBY_PLAYERS.slice().sort(),
    "fresh lobby roster must be the 5 seeded players",
  );
  const pastFresh = (await publicSnapshot(S.organizer, S.ids.past)).body.snapshot;
  assert.equal(pastFresh.tournament.state, "COMPLETED", "fresh past event state");

  // Fresh Holiday Knockout: 8-player IN_PROGRESS Single Elimination, Round 1 seeded.
  const knockoutFresh = (await publicSnapshot(S.organizer, S.ids.knockout)).body.snapshot;
  assert.equal(knockoutFresh.tournament.name, EVENT_NAMES.knockout, "fresh knockout name");
  assert.equal(knockoutFresh.tournament.format, "SINGLE_ELIMINATION", "fresh knockout format");
  assert.equal(knockoutFresh.tournament.state, "IN_PROGRESS", "fresh knockout state");
  assert.equal(knockoutFresh.tournament.current_round, 1, "fresh knockout current round");
  assert.equal(knockoutFresh.participants.length, 8, "fresh knockout field size");
  const knockoutFreshRound = activeRoundOf(knockoutFresh);
  assert.equal(knockoutFreshRound.number, 1, "fresh knockout active round");
  assert.equal(knockoutFreshRound.matches.length, 4, "fresh knockout Quarterfinals");
  assert.deepEqual(
    knockoutFreshRound.matches.map((m) => m.status).sort(),
    ["CONFIRMED", "CONFIRMED", "OPEN", "PENDING_CONFIRM"],
    "fresh knockout Quarterfinal states",
  );

  // Old ids are gone: no demo state leaks across the reset.
  const oldLobby = await ctxGetJson(
    S.organizer,
    "/api/t/" + encodeURIComponent(oldIds.lobby) + "/snapshot",
  );
  assert.ok(
    oldLobby.status === 404 || oldLobby.status === 410,
    "old lobby id should be purged after reset, got " + oldLobby.status,
  );
  const oldKnockout = await ctxGetJson(
    S.organizer,
    "/api/t/" + encodeURIComponent(oldIds.knockout) + "/snapshot",
  );
  assert.ok(
    oldKnockout.status === 404 || oldKnockout.status === 410,
    "old knockout id should be purged after reset, got " + oldKnockout.status,
  );

  // Visit the fresh lobby to prove it is back in REGISTERING with 5 players (no Kofi).
  await selectRailEvent(page, S.ids.lobby, EVENT_NAMES.lobby);
  await page.locator(".lobby-stage").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 5", { exact: true });
  await waitFor(async () => (await rosterNames(page)).length === 5, {
    label: "fresh lobby to show 5 players",
  });
  assert.ok(!(await rosterNames(page)).includes(WALK_IN_PLAYER), "Kofi must be gone after reset");
  assert.deepEqual((await rosterNames(page)).slice().sort(), LOBBY_PLAYERS.slice().sort());

  return (
    "Reset Data recreated fresh ids (" +
    S.ids.lobby +
    "/" +
    S.ids.live +
    "/" +
    S.ids.past +
    "/" +
    S.ids.knockout +
    "): reset API returned fresh lobby_id/live_id/past_id/knockout_id matching all 4 seeded events — Friday Night Swiss REGISTERING with 5 players, Store Championship Round 2 with 1 dispute + all 5 states, Summer Showdown COMPLETED/PAST, Holiday Knockout 8-player Single Elimination Round 1; old ids purged"
  );
}

/* ------------------------------------------------------------------ */
/* Stage 9 - Lock + 1-click Enter Demo Organizer                      */
/* ------------------------------------------------------------------ */

async function stage9LockUnlock() {
  const page = S.page;
  await waitForText(page.locator(".app-topbar__title"), EVENT_NAMES.lobby, { exact: true });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 5", { exact: true });

  const lockButton = page.locator(".rail-auth").getByRole("button", { name: "Lock", exact: true });
  await lockButton.waitFor({ state: "visible", timeout: 10000 });
  await lockButton.click();

  await page.locator('[data-testid="organizer-active"]').waitFor({ state: "detached", timeout: 10000 });
  await waitForText(page.locator(".rail-auth"), "Organizer Locked");
  await page.getByRole("button", { name: "Present", exact: true }).waitFor({ state: "visible" }); // page still live while locked

  const enter = page.locator('[data-testid="demo-enter-organizer"]');
  await enter.waitFor({ state: "visible", timeout: 10000 });
  await waitForText(enter, "Enter Demo Organizer", { exact: true });
  await page.locator('[data-testid="demo-rail-enter-organizer"]').waitFor({ state: "visible", timeout: 10000 });
  // Locked: organizer-only actions vanish; no passcode prompt is required.
  assert.equal(await page.locator('[data-testid="demo-walk-in"]').count(), 0, "walk-in hidden while locked");
  assert.equal(await page.locator(".lobby-start").count(), 0, "SHUFFLE & START hidden while locked");
  assert.equal(await page.locator("#rail-past-title").count(), 0, "PAST group hidden to a locked desk");

  // 1-click unlock, no passcode typed.
  await enter.click();
  await page.locator('[data-testid="organizer-active"]').waitFor({ state: "visible", timeout: 10000 });
  await waitFor(async () => (await page.locator('[data-testid="demo-enter-organizer"]').count()) === 0, {
    label: "Enter Demo Organizer button to disappear after 1-click unlock",
  });
  await waitForText(page.locator(".app-topbar__title"), EVENT_NAMES.lobby, { exact: true });
  await page.locator('[data-testid="demo-walk-in"]').waitFor({ state: "visible", timeout: 10000 });
  await page.locator(".lobby-start").waitFor({ state: "visible", timeout: 10000 });
  await page.locator("#rail-past-title").waitFor({ state: "visible", timeout: 10000 });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 5", { exact: true });

  return "Lock dropped the organizer session (Enter Demo Organizer + Organizer Locked appeared); 1-click Enter Demo Organizer restored Organizer Active, walk-in/start/past with no passcode";
}

/* ------------------------------------------------------------------ */
/* Stage C - capture: smooth 1200x750 walkthrough into animated WebP  */
/* ------------------------------------------------------------------ */

const PILLOW_WEBP_SCRIPT = [
  "import sys, os, json",
  "from PIL import Image",
  "frames_dir, out_path = sys.argv[1], sys.argv[2]",
  "durations = json.loads(sys.argv[3])",
  "quality = int(sys.argv[4])",
  "paths = sorted(os.path.join(frames_dir, name) for name in os.listdir(frames_dir) if name.startswith('frame-') and name.endswith('.png'))",
  "assert len(paths) == len(durations), (len(paths), len(durations))",
  "images = []",
  "for p in paths:",
  "    im = Image.open(p).convert('RGB')",
  "    assert im.size == (1440, 900), (p, im.size)",
  "    images.append(im.resize((1200, 750), Image.Resampling.LANCZOS))",
  "images[0].save(out_path, format='WEBP', save_all=True, append_images=images[1:], duration=durations, loop=0, quality=quality, method=4)",
  "check = Image.open(out_path)",
  "durs = []",
  "for i in range(check.n_frames):",
  "    check.seek(i)",
  "    check.load()",
  "    durs.append(check.info.get('duration'))",
  "print(json.dumps({'frames': check.n_frames, 'width': check.width, 'height': check.height, 'size': os.path.getsize(out_path), 'durations': durs, 'total_ms': sum(durs), 'loop': check.info.get('loop')}))",
].join("\n");

async function stageWalkthrough() {
  if (!CAPTURE) return "skipped (--capture not passed)";
  const page = S.page;

  S.framesDir = fs.mkdtempSync(path.join(os.tmpdir(), "homebracket-demo-walkthrough-"));
  const frames = [];

  const pushFrame = async (name, dwell, { settleMs = 650, animations = "disabled" } = {}) => {
    await settle(page, settleMs);
    const file = path.join(
      S.framesDir,
      "frame-" + String(frames.length).padStart(2, "0") + ".png",
    );
    await page.screenshot({ path: file, animations });
    frames.push({ file, name, dwell });
  };

  // Keep the desktop 1440x900 viewport so the 3-column grid (rail + stage +
  // docked 390x844 phone) never falls into the <1180px overlay; Pillow
  // downscales every frame to the 1200x750 (16:10) gallery size.

  // Clean reset run starts from a fresh seeded state, Friday Night Swiss in the Lobby.
  const beforeIds = { ...S.ids };
  await page.locator('[data-testid="demo-reset-btn"]').click();
  await waitForText(page.locator(".app-toast"), "Demo data reset — the seeded events are back.", {
    timeout: 15000,
  });
  await waitFor(
    async () => {
      const list = await adminTournamentList(S.organizer);
      const byName = new Map(list.map((t) => [t.name, t]));
      if (
        !byName.has(EVENT_NAMES.lobby) ||
        !byName.has(EVENT_NAMES.live) ||
        !byName.has(EVENT_NAMES.past) ||
        !byName.has(EVENT_NAMES.knockout)
      ) {
        return false;
      }
      const next = {
        lobby: byName.get(EVENT_NAMES.lobby).id,
        live: byName.get(EVENT_NAMES.live).id,
        past: byName.get(EVENT_NAMES.past).id,
        knockout: byName.get(EVENT_NAMES.knockout).id,
      };
      if (
        next.lobby === beforeIds.lobby ||
        next.live === beforeIds.live ||
        next.past === beforeIds.past ||
        next.knockout === beforeIds.knockout
      ) {
        return false;
      }
      S.ids = next;
      return true;
    },
    { timeout: 15000, label: "capture-run reset to produce 4 fresh seeded events" },
  );
  await waitForText(page.locator(".app-topbar__title"), EVENT_NAMES.lobby, { exact: true });
  await page.locator(".lobby-stage").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 5", { exact: true });

  // 1. Lobby Check-In wall (5 players).
  await pushFrame("Lobby Check-In", 2400, { settleMs: 700 });

  // 2. + Simulate Walk-In (Kofi pops in live).
  await page.locator('[data-testid="demo-walk-in"]').click();
  await waitForText(page.locator("#lobby-roster-title"), "PLAYERS · 6", { exact: true });
  await waitFor(async () => (await rosterNames(page)).includes(WALK_IN_PLAYER), {
    label: "walk-in Kofi on the Lobby wall",
  });
  await pushFrame("+ Simulate Walk-In", 2400, { settleMs: 700 });

  // 3. Live Phone Preview open (docked 390x844 iframe shows Maya CHECKED IN).
  await page.locator('[data-testid="demo-phone-toggle"]').click();
  const frame = page.frameLocator('iframe[title="Live player phone preview"]');
  await page.locator('[data-testid="demo-phone-drawer"]').waitFor({ state: "visible", timeout: 10000 });
  await frame.locator(".pass-name").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(frame.locator(".pass-name"), "Maya", { exact: true });
  await waitForText(frame.locator(".pass-card .stamp"), "CHECKED IN", { exact: true });
  await pushFrame("Live Phone Preview", 2600, { settleMs: 750 });

  // 4. SHUFFLE & START ROUND 1 — catch the shuffle burst frame.
  const lobbySnap = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  const lobbyMaya = lobbySnap.participants.find((p) => p.display_name === "Maya");
  await page.locator(".lobby-join__cta .lobby-start").click();
  const burst = page.locator(".shuffle-burst");
  let burstCaptured = false;
  try {
    await burst.waitFor({ state: "visible", timeout: 1500 });
    await sleep(240);
    const file = path.join(
      S.framesDir,
      "frame-" + String(frames.length).padStart(2, "0") + ".png",
    );
    await page.screenshot({ path: file, animations: "allow" });
    frames.push({ file, name: "Shuffle & Start Round 1", dwell: 1500 });
    burstCaptured = true;
  } catch {
    /* Fallback below captures the Round 1 live bracket instead. */
  }
  await frame.locator(".match-notice").waitFor({ state: "visible", timeout: 15000 });
  await waitForText(frame.locator(".match-notice__title"), "ROUND 1 IS LIVE!", { exact: true });
  await waitFor(async () => (await page.locator('.match-card[data-status="OPEN"]').count()) >= 1, {
    timeout: 15000,
    label: "Round 1 bracket cards",
  });
  if (!burstCaptured) {
    await pushFrame("Shuffle & Start Round 1", 1500, { settleMs: 600 });
  }

  // 5. Phone ROUND 1 IS LIVE! over SSE (banner + YOUR TABLE + I WON).
  await waitForText(frame.locator(".pass-hero-label"), "YOUR TABLE", { exact: true });
  await frame.getByRole("button", { name: "I WON", exact: true }).waitFor({ state: "visible", timeout: 10000 });
  await pushFrame("Phone ROUND 1 IS LIVE!", 2800, { settleMs: 700 });

  // 6. Tap I WON in the phone preview -> laptop card flips PENDING / 1/2 CONFIRMED.
  const roundSnap = (await publicSnapshot(S.organizer, S.ids.lobby)).body.snapshot;
  const mayaMatch = matchForParticipant(roundSnap, lobbyMaya.id);
  assert.ok(mayaMatch, "Maya Round 1 match for the capture run");
  const laptopCard = page.locator('.match-card[data-match-id="' + mayaMatch.id + '"]');
  await laptopCard.waitFor({ state: "visible", timeout: 10000 });
  await frame.getByRole("button", { name: "I WON", exact: true }).click();
  await waitFor(async () => (await laptopCard.getAttribute("data-status")) === "PENDING_CONFIRM", {
    timeout: 15000,
    label: "laptop card PENDING after I WON (capture run)",
  });
  await waitForText(laptopCard.locator(".match-card__strip"), "1/2 CONFIRMED", { exact: true });
  await waitForText(frame.locator(".pass-wait"), "to confirm (1/2)");
  await pushFrame("Tap I WON on Phone → Laptop flips PENDING", 2800, { settleMs: 700 });

  // 7. Store Championship Dispute Inspector.
  await closePhonePreviewAndTab();
  await selectRailEvent(page, S.ids.live, EVENT_NAMES.live);
  await page.locator('.match-card[data-status="DISPUTED"]').first().waitFor({ state: "visible", timeout: 15000 });
  const jump = page.locator(".dispute-jump");
  await waitForText(jump, "1 DISPUTE — REVIEW");
  await jump.click();
  const inspector = page.locator('[data-testid="match-inspector"]');
  await inspector.waitFor({ state: "visible", timeout: 10000 });
  await waitForText(inspector.locator(".pill--disputed"), "DISPUTED", { exact: true });
  await waitForText(inspector.locator(".dispute-banner"), "Result mismatch — pick the winner.");
  await pushFrame("Store Championship — Dispute Inspector", 3000, { settleMs: 750 });

  // 8. Pick winner + reason + OVERRIDE RESULT -> FINAL.
  const winnerSelect = inspector.locator("#inspector-winner");
  const optionValues = await winnerSelect.locator("option").evaluateAll((options) => options.map((o) => o.value));
  const winnerId = optionValues.find((value) => value && value.length > 0);
  assert.ok(winnerId, "winner option for the capture override");
  await winnerSelect.selectOption(winnerId);
  await inspector.locator("#inspector-reason").fill("Verified at table");
  await inspector.getByRole("button", { name: "Override Result", exact: true }).click();
  await waitForText(
    page.locator(".app-toast"),
    "Match result overridden — reason recorded in the audit log.",
    { timeout: 10000 },
  );
  await waitFor(
    async () => (await textOf(inspector.locator(".chip-row .pill").first())) === "CONFIRMED",
    { timeout: 15000, label: "inspector CONFIRMED (capture run)" },
  );
  await inspector.locator(".inspector__seat.is-winner").waitFor({ state: "visible", timeout: 10000 });
  await waitFor(async () => (await page.locator(".dispute-jump").count()) === 0, {
    label: "dispute jump gone (capture run)",
  });
  await pushFrame("Override Result → FINAL", 3000, { settleMs: 700 });

  // 9. Summer Showdown Champion.
  await selectRailEvent(page, S.ids.past, EVENT_NAMES.past);
  await page.locator(".champion-banner").waitFor({ state: "visible", timeout: 15000 });
  const champion = await textOf(page.locator(".champion-banner__name"));
  assert.ok(champion.length > 0 && champion !== "CHAMPION", "champion name should be rendered");
  await waitForText(page.locator(".champion-banner"), "TOURNAMENT CHAMPION");
  await pushFrame("Summer Showdown — Champion", 3000, { settleMs: 750 });

  // Assemble animated WebP with Python Pillow (loop=0, < 3 MB).
  const durations = frames.map((f) => f.dwell);
  const totalMs = durations.reduce((sum, d) => sum + d, 0);
  assert.ok(
    totalMs >= 22000 && totalMs <= 26000,
    "walkthrough dwell total should be ~22-26s, got " + totalMs + "ms",
  );
  const outPath = path.join(IMG_DIR, "demo-walkthrough.webp");
  let info = null;
  for (const quality of [84, 78, 72, 66, 60, 54, 48]) {
    const res = spawnSync(
      "python",
      ["-c", PILLOW_WEBP_SCRIPT, S.framesDir, outPath, JSON.stringify(durations), String(quality)],
      { encoding: "utf8" },
    );
    if (res.status !== 0) {
      throw new Error("Pillow animated WebP assembly failed: " + (res.stderr || "").slice(-1500));
    }
    info = JSON.parse(res.stdout.trim().split(/\r?\n/).pop());
    if (info.size < 3 * 1024 * 1024) break;
  }
  assert.ok(info, "Pillow output");
  assert.equal(info.frames, frames.length, "WebP frame count");
  assert.equal(info.width, 1200, "WebP width");
  assert.equal(info.height, 750, "WebP height");
  assert.equal(info.loop, 0, "WebP loop=0 (infinite)");
  assert.equal(info.total_ms, totalMs, "WebP duration total");
  assert.ok(info.size < 3 * 1024 * 1024, "WebP size must be < 3 MB, got " + info.size);
  assert.ok(info.total_ms >= 22000 && info.total_ms <= 26000, "WebP total playback 22-26s");
  assert.deepEqual(info.durations, durations, "WebP per-frame dwell times");
  S.captured.push("demo-walkthrough.webp");
  S.shots.push(
    "demo-walkthrough.webp (" +
      info.width +
      "x" +
      info.height +
      ", " +
      info.frames +
      " frames, " +
      (info.total_ms / 1000).toFixed(1) +
      "s, " +
      (info.size / 1024 / 1024).toFixed(2) +
      " MB, loop=0, dwell " +
      durations.map((d) => (d / 1000).toFixed(1)).join("/") +
      "s)",
  );

  return (
    "demo-walkthrough.webp: " +
    info.frames +
    " frames @ " +
    info.width +
    "x" +
    info.height +
    ", " +
    (info.total_ms / 1000).toFixed(1) +
    "s total, " +
    (info.size / 1024 / 1024).toFixed(2) +
    " MB, loop=0; frames: " +
    frames.map((f) => f.name).join(" -> ")
  );
}

/* ------------------------------------------------------------------ */
/* Strict global invariants                                            */
/* ------------------------------------------------------------------ */

async function globalInvariants() {
  // No browser storage anywhere. Contexts intentionally closed mid-run
  // (e.g. cast-tv-display) were verified before close and are skipped here.
  let verifiedContexts = 0;
  for (const entry of registry) {
    if (entry.storageVerified) {
      verifiedContexts += 1;
      continue;
    }
    await assertNoBrowserStorage(entry.context, entry.label);
    verifiedContexts += 1;
  }

  // Strict listeners across every page/context.
  assert.deepEqual(telemetry.pageErrors, [], "uncaught page errors (see summary)");
  const { expected, unexpected } = splitConsoleErrors();
  assert.equal(
    unexpected.length,
    0,
    "browser console errors outside the documented locked /api/admin/session 401 probe" +
      (LITERAL_ZERO_CONSOLE ? " (literal-zero mode forbids the probe allowlist)" : "") +
      " (see summary)",
  );
  assert.equal(
    expected.length,
    1,
    "expected exactly one documented locked GET /api/admin/session 401 browser log on the organizer laptop",
  );
  assert.equal(expected[0].label, "organizer-laptop", "the expected probe log must come from the organizer laptop");
  assert.equal(telemetry.externalRequests.length, 0, "external (non-loopback/data/blob) network requests");

  return (
    telemetry.totalRequests +
    " browser requests observed, all loopback/data/blob; 0 unexpected console errors (" +
    expected.length +
    " documented locked-session 401 probe log); 0 page errors; 0 storage entries across " +
    verifiedContexts +
    " contexts"
  );
}

/* ------------------------------------------------------------------ */
/* Cleanup                                                             */
/* ------------------------------------------------------------------ */

function removeTempDir(dir, prefix, errors, label) {
  if (!dir) return;
  const resolved = path.resolve(dir);
  const osTmp = path.resolve(os.tmpdir());
  if (!resolved.startsWith(osTmp + path.sep) || !path.basename(resolved).startsWith(prefix)) {
    errors.push("refusing to remove unexpected temp path " + resolved);
    return;
  }
  try {
    fs.rmSync(resolved, { recursive: true, force: true });
    if (fs.existsSync(resolved)) errors.push(label + " still exists after removal: " + resolved);
  } catch (error) {
    errors.push(label + " removal: " + error.message);
  }
}

async function cleanup() {
  const errors = [];
  if (browser) {
    try {
      await browser.close();
    } catch (error) {
      errors.push("browser close: " + error.message);
    }
    browser = null;
  }
  if (S.child && !S.childExited) {
    try {
      S.child.kill();
    } catch (error) {
      errors.push("child kill: " + error.message);
    }
    const exit = await Promise.race([
      S.childExit,
      sleep(8000).then(() => ({ code: null, signal: null, timedOut: true })),
    ]);
    if (exit.timedOut) {
      try {
        S.child.kill("SIGKILL");
      } catch {
        /* ignore */
      }
      await Promise.race([S.childExit, sleep(3000).then(() => ({ timedOut: true }))]);
    }
    // On Windows a kill may surface as signalCode with exitCode === null; the
    // exit event (S.childExit) is the authoritative termination signal.
    if (!S.childExited) errors.push("homebracket.exe did not exit after kill");
  }
  removeTempDir(S.framesDir, "homebracket-demo-walkthrough-", errors, "temp frames dir");
  removeTempDir(S.tmpDir, "homebracket-demo-e2e-", errors, "temp dir");
  assert.deepEqual(errors, [], "cleanup errors");
  return "browser closed; homebracket.exe exited; temp frames/temp dir removed";
}

/* ------------------------------------------------------------------ */
/* Runner and reporting                                                */
/* ------------------------------------------------------------------ */

async function recordStage(id, name, fn) {
  const begin = Date.now();
  try {
    const detail = await fn();
    results.push({ id, name, status: "PASS", ms: Date.now() - begin, detail });
    console.log("[PASS] Stage " + id + " - " + name + " (" + ((Date.now() - begin) / 1000).toFixed(1) + "s)");
  } catch (error) {
    results.push({ id, name, status: "FAIL", ms: Date.now() - begin, error });
    console.log("[FAIL] Stage " + id + " - " + name + " (" + ((Date.now() - begin) / 1000).toFixed(1) + "s)");
    console.log("       " + String(error.message).split("\n")[0]);
  }
}

function printSummary(elapsedMs) {
  console.log("\n================ HomeBracket Demo Mode E2E" + (CAPTURE ? " (+ --capture)" : "") + " ================");
  for (const result of results) {
    const seconds = (result.ms / 1000).toFixed(1) + "s";
    console.log((result.status === "PASS" ? "PASS" : "FAIL") + "  stage " + result.id + "  " + result.name + "  [" + seconds + "]");
    if (result.status === "PASS") {
      console.log("        " + result.detail);
    } else {
      console.log("        ERROR: " + (result.error?.stack ?? result.error));
    }
  }
  const consoleSplit = splitConsoleErrors();
  console.log("Console errors total (page.on('console') type=error): " + telemetry.consoleErrors.length);
  console.log("  application / unexpected console errors: " + consoleSplit.unexpected.length);
  console.log(
    "  expected locked-session GET /api/admin/session 401 browser resource logs (allowlisted): " +
      consoleSplit.expected.length,
  );
  for (const item of consoleSplit.unexpected.slice(0, 15)) {
    console.log("  - UNEXPECTED [" + item.label + "] " + item.text + (item.url ? "  @ " + item.url : ""));
  }
  console.log("Uncaught page errors: " + telemetry.pageErrors.length);
  for (const item of telemetry.pageErrors.slice(0, 10)) {
    console.log("  - [" + item.label + "] " + item.message + (item.url ? "  @ " + item.url : ""));
  }
  console.log("External requests: " + telemetry.externalRequests.length);
  for (const item of telemetry.externalRequests.slice(0, 15)) {
    console.log("  - [" + item.label + "] " + item.method + " " + item.url);
  }
  console.log("Total browser requests observed: " + telemetry.totalRequests);
  console.log("Requests by host: " + JSON.stringify(telemetry.requestsByHost));
  if (S.shots.length > 0) {
    console.log("Captured showcase images:");
    for (const shot of S.shots) console.log("  - " + shot);
  }
  console.log("Execution time: " + (elapsedMs / 1000).toFixed(1) + "s");
  const failed = results.filter((result) => result.status === "FAIL").length;
  const clean =
    failed === 0 &&
    splitConsoleErrors().unexpected.length === 0 &&
    telemetry.pageErrors.length === 0 &&
    telemetry.externalRequests.length === 0;
  console.log("Stages passed: " + (results.length - failed) + "/" + results.length);
  console.log("RESULT: " + (clean ? "PASS" : "FAIL"));
  if (clean) console.log("All Demo Mode E2E assertions passed (exit 0).");
}

async function main() {
  const stages = [
    [1, "Standalone embedded demo binary boot (ephemeral in-memory SQLite)", stage1Boot],
    [2, "HB_ADMIN_PASSCODE is never logged in Demo Mode", stage2PasscodeLogHygiene],
    [3, "Auto-unlocked demo workspace, 4 seeded events, Holiday Knockout Arena, 5 match states, dispute inspector", stage3Workspace],
    [4, "Dark Tavern TV display (/t/:id/display) capture", stage4DarkTavernDisplay],
    [5, "Lobby check-in (5 players), + Simulate Walk-In (Kofi), Live Phone Preview, two-tab player pass", stage5Lobby],
    [6, "Shuffle & Start Round 1, phone ROUND 1 IS LIVE! over SSE, My Match | Standings, I WON -> PENDING", stage6ShuffleAndPhone],
    [7, "Simulate Player Reports + dispute override to FINAL", stage7SimulateAndOverride],
    [8, "Reset Data restores the fresh 4-event seeded state (incl. knockout_id)", stage8Reset],
    [9, "Lock + 1-click Enter Demo Organizer", stage9LockUnlock],
    ["C", "Capture walkthrough frames and assemble docs/images/demo-walkthrough.webp", stageWalkthrough],
  ];
  try {
    for (const [id, name, fn] of stages) {
      await recordStage(id, name, fn);
    }
    await recordStage("G", "Global strict invariants (pageerror / network / storage / console)", globalInvariants);
  } finally {
    await recordStage(10, "Cleanup (browser, child homebracket.exe, temp dirs)", cleanup);
  }

  const elapsed = Date.now() - startedAt;
  printSummary(elapsed);
  const failed = results.filter((result) => result.status === "FAIL").length;
  const clean =
    failed === 0 &&
    splitConsoleErrors().unexpected.length === 0 &&
    telemetry.pageErrors.length === 0 &&
    telemetry.externalRequests.length === 0;
  process.exitCode = clean ? 0 : 1;
}

main().catch(async (error) => {
  console.error("Unexpected runner failure:", error);
  try {
    await cleanup();
  } catch {
    /* cleanup already reported */
  }
  process.exitCode = 1;
});
