import { describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  COOKIE_BLOCKED_MESSAGE,
  COOKIE_DISCLOSURE,
  COOKIE_DISCLOSURE_ARIA_DESCRIBEDBY,
  COOKIE_DISCLOSURE_ID,
  COOKIE_DISCLOSURE_SHA256,
  COOKIE_DISCLOSURE_TEST_ID,
  COOKIE_DISCLOSURE_TEXT,
  JOIN_SUBMIT_TEST_ID,
  LEAVE_CLEAR_LABEL,
  PRIVACY_NOTICE,
  PRIVACY_NOTICE_ID,
  RECOVERY_CLAIM_LABEL,
  RECOVERY_UNAVAILABLE_MESSAGE,
  privacyNoticeFor,
} from "../copy/cookieDisclosure";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../..");
const COPY_MODULE = path.join(WEB_ROOT, "src", "copy", "cookieDisclosure.ts");

const CANONICAL_TITLE = "Your pass: one cookie, and nothing else.";
const CANONICAL_BODY =
  "HomeBracket has no logins, accounts, emails or phone numbers. When you join this event, your browser stores one random session cookie (its name starts with hb_p_) so the bracket knows which player you are: that is what lets you report your matches and come straight back after a refresh or a dropped Wi-Fi signal. That is all the cookie is for. There is no tracking, no analytics, no advertising, and nothing sent to anyone else. If you leave or clear browser cookies, this browser is disconnected from the event - ask the organizer for a one-time recovery QR if you lose your pass. When the tournament ends, your pass and its cookie stop working. You can tap Leave / Clear Pass at any time to disconnect right away. The shop may keep a local attendance list under your display name; ask the organizer to see it, or to have it forgotten.";
const PINNED_SHA256 =
  "92c7fe3a7cb969ddf78b8c559d5cbd1edda652d010161d349a9e6af855acbd26";

function normalize(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

describe("cookie disclosure: canonical single source", () => {
  it("is the exact §3.3 copy, byte for byte", () => {
    expect(COOKIE_DISCLOSURE.title).toBe(CANONICAL_TITLE);
    expect(COOKIE_DISCLOSURE.body).toBe(CANONICAL_BODY);
    expect(COOKIE_DISCLOSURE.link).toEqual({
      label: "How we handle your data",
      href: "/privacy",
    });
    expect(COOKIE_DISCLOSURE.buttonLabel).toBe("Join event");
  });

  it("keeps its pinned SHA-256 snapshot", () => {
    const digest = createHash("sha256").update(COOKIE_DISCLOSURE_TEXT, "utf8").digest("hex");
    expect(digest).toBe(PINNED_SHA256);
    expect(COOKIE_DISCLOSURE_SHA256).toBe(PINNED_SHA256);
    expect(COOKIE_DISCLOSURE_TEXT).toContain(COOKIE_DISCLOSURE.title);
    expect(COOKIE_DISCLOSURE_TEXT).toContain(COOKIE_DISCLOSURE.body);
    expect(COOKIE_DISCLOSURE_TEXT).toContain("/privacy");
    expect(COOKIE_DISCLOSURE_TEXT).toContain("Join event");
  });

  it("contains every required plain-English phrase", () => {
    const text = normalize(
      `${COOKIE_DISCLOSURE.title} ${COOKIE_DISCLOSURE.body} ${COOKIE_DISCLOSURE.link.label} ${COOKIE_DISCLOSURE.link.href} ${COOKIE_DISCLOSURE.buttonLabel}`,
    );
    for (const phrase of [
      "no logins",
      "one random session cookie",
      "hb_p_",
      "no tracking",
      "nothing sent to anyone else",
      "recovery QR",
      "When the tournament ends",
      "Leave / Clear Pass",
      "local attendance list",
      "/privacy",
      "no analytics",
      "no advertising",
      "refresh or a dropped Wi-Fi signal",
    ]) {
      expect(text.toLowerCase(), phrase).toContain(phrase.toLowerCase());
    }
  });

  it("is a notice, not a consent gate", () => {
    const lower = normalize(
      `${COOKIE_DISCLOSURE.title} ${COOKIE_DISCLOSURE.body} ${COOKIE_DISCLOSURE.buttonLabel}`,
    ).toLowerCase();
    expect(lower).not.toContain("accept cookies");
    expect(lower).not.toContain("consent");
    expect(lower).not.toContain("marketing");
    expect(lower).not.toContain("tick the box");
    expect(lower).toContain("nothing sent to anyone else");
  });

  it("exports the canonical DOM ids and labels", () => {
    expect(COOKIE_DISCLOSURE_ID).toBe("cookie-disclosure");
    expect(COOKIE_DISCLOSURE_TEST_ID).toBe("cookie-disclosure");
    expect(COOKIE_DISCLOSURE_ARIA_DESCRIBEDBY).toBe("cookie-disclosure");
    expect(JOIN_SUBMIT_TEST_ID).toBe("join-submit");
    expect(COOKIE_DISCLOSURE.id).toBe("cookie-disclosure");
    expect(COOKIE_DISCLOSURE.testId).toBe("cookie-disclosure");
    expect(RECOVERY_CLAIM_LABEL).toBe("Claim My Pass");
    expect(LEAVE_CLEAR_LABEL).toBe("Leave / Clear Pass");
    expect(RECOVERY_UNAVAILABLE_MESSAGE).toBe(
      "This QR has expired or was already used — ask the organizer for a fresh one.",
    );
  });

  it("explains a cookie-blocked browser without a fallback identifier", () => {
    expect(COOKIE_BLOCKED_MESSAGE).toBe(
      "HomeBracket keeps your pass in one session cookie, and this browser blocked it. Nothing was saved on your device. Enable cookies for this site, or ask the organizer for a counter pass.",
    );
    expect(COOKIE_BLOCKED_MESSAGE.toLowerCase()).toContain("nothing was saved on your device");
  });
});

describe("cookie disclosure: both join routes import the single module", () => {
  function sourceFiles(): string[] {
    const files: string[] = [];
    const walk = (dir: string): void => {
      if (!existsSync(dir)) return;
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          if (entry.name === "__tests__" || entry.name === "node_modules") continue;
          walk(full);
        } else if (/\.(ts|tsx)$/.test(entry.name)) {
          files.push(full);
        }
      }
    };
    walk(path.join(WEB_ROOT, "src"));
    return files;
  }

  it("has no duplicated canonical disclosure literal outside the copy module", () => {
    const copyReal = path.resolve(COPY_MODULE);
    for (const file of sourceFiles()) {
      if (path.resolve(file) === copyReal) continue;
      const text = readFileSync(file, "utf8");
      expect(text, file).not.toContain(CANONICAL_TITLE);
      expect(text, file).not.toContain("HomeBracket has no logins, accounts, emails or phone numbers.");
    }
  });

  it("renders the disclosure from the module, before the join submit, with aria-describedby", () => {
    const consumers = sourceFiles().filter((file) => {
      if (path.resolve(file) === path.resolve(COPY_MODULE)) return false;
      const text = readFileSync(file, "utf8");
      return (
        /data-testid=["']cookie-disclosure["']/.test(text) ||
        /id=["']cookie-disclosure["']/.test(text) ||
        /COOKIE_DISCLOSURE/.test(text)
      );
    });

    // t5/t6/t7 create the surface components after this foundation task. Once
    // any consumer exists it must follow the canonical rules below.
    if (consumers.length === 0) {
      expect(existsSync(COPY_MODULE)).toBe(true);
      return;
    }

    for (const file of consumers) {
      const text = readFileSync(file, "utf8");
      expect(text, `${file} must import COOKIE_DISCLOSURE`).toMatch(
        /import\s*\{[^}]*COOKIE_DISCLOSURE[^}]*\}\s*from\s*["'][^"']*copy\/cookieDisclosure["']/,
      );
      expect(text, `${file} must render data-testid="cookie-disclosure"`).toMatch(
        /data-testid=["']cookie-disclosure["']/,
      );
      expect(text, `${file} must render id="cookie-disclosure"`).toMatch(
        /id=["']cookie-disclosure["']/,
      );
      expect(text, `${file} must put aria-describedby on the join submit`).toMatch(
        /aria-describedby=["']cookie-disclosure["']/,
      );
      expect(text, `${file} submit button must carry data-testid="join-submit"`).toMatch(
        /data-testid=["']join-submit["']/,
      );
      const disclosureAt = text.indexOf("data-testid=\"cookie-disclosure\"");
      const submitAt = text.indexOf("data-testid=\"join-submit\"");
      expect(disclosureAt, `${file} disclosure JSX order`).toBeGreaterThanOrEqual(0);
      expect(submitAt, `${file} submit JSX order`).toBeGreaterThan(disclosureAt);
      expect(text, `${file} must not render a consent checkbox`).not.toMatch(
        /type=["']checkbox["'][^>]*consent|cookie-consent|accept cookies/i,
      );
      expect(text, `${file} must not gate the join form in a dialog`).not.toMatch(
        /<dialog[^>]*cookie-disclosure|cookie-disclosure[^>]*role=["']dialog["']/,
      );
    }
  });
});

describe("/privacy Art. 13 notice", () => {
  it("is complete and names the required elements", () => {
    const notice = PRIVACY_NOTICE;
    expect(notice.id).toBe(PRIVACY_NOTICE_ID);
    expect(notice.id).toBe("privacy-notice");
    const text = normalize(
      [notice.title, notice.intro, ...notice.sections.flatMap((s) => [s.heading, ...s.paragraphs])].join(" "),
    );
    for (const phrase of [
      "controller",
      "what is kept and why",
      "legal bases",
      "legitimate interest",
      "12 hours",
      "90 days",
      "365 days",
      "Your rights",
      "supervisory authority",
      "third parties",
      "no profiling",
      "no automated decision-making",
      "international transfers",
      "Cloudflare",
      "counter",
      "one strictly necessary session cookie",
      "HttpOnly",
      "SameSite",
      "Anonymous Player #N",
      "No identity is kept in any other browser store",
    ]) {
      expect(text.toLowerCase(), phrase).toContain(phrase.toLowerCase());
    }
    expect(text.toLowerCase()).toContain("nothing is sold or shared");
  });

  it("uses the server-configured controller name when available", () => {
    const notice = privacyNoticeFor("  Pixel Palace  ");
    expect(notice.controller).toBe("Pixel Palace");
    const text = normalize(notice.sections.flatMap((s) => s.paragraphs).join(" "));
    expect(text).toContain("Pixel Palace");
    expect(notice.sections.map((s) => s.id)).toEqual(
      PRIVACY_NOTICE.sections.map((s) => s.id),
    );
  });

  it("falls back to a neutral controller label when unset", () => {
    expect(privacyNoticeFor(null).controller).toBe(privacyNoticeFor(undefined).controller);
    expect(privacyNoticeFor("   ").controller.toLowerCase()).toContain("venue");
  });
});
