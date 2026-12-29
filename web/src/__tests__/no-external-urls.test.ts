import { describe, expect, it } from "vitest";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../..");
const SRC_ROOT = path.join(WEB_ROOT, "src");
const INDEX_HTML = path.join(WEB_ROOT, "index.html");

const EXTERNAL_URL = /\bhttps?:\/\/[^\s"'<>)]+/i;
const PROTOCOL_RELATIVE_URL = /(?:src|href)\s*=\s*["']\/\/[^"']+/i;
const TRACKER_STRINGS = [
  "google-analytics",
  "googletagmanager",
  "gtag(",
  "plausible.io",
  "mixpanel",
  "segment.com",
  "sentry-cdn",
  "hotjar",
  "facebook.net",
  "fonts.googleapis.com",
  "fonts.gstatic.com",
  "cdn.jsdelivr.net",
  "unpkg.com",
  "cdnjs.cloudflare.com",
  "use.typekit.net",
];
const TRACKER_PACKAGES = [
  "@sentry",
  "mixpanel",
  "plausible",
  "google-analytics",
  "@segment",
  "hotjar",
  "react-ga",
];

function walk(dir: string, extensions: RegExp): string[] {
  const files: string[] = [];
  if (!existsSync(dir)) return files;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "__tests__" || entry.name === "node_modules") continue;
      files.push(...walk(full, extensions));
    } else if (extensions.test(entry.name)) {
      files.push(full);
    }
  }
  return files;
}

describe("no third-party requests or trackers", () => {
  it("has zero http(s) or protocol-relative URLs in web/src runtime files", () => {
    const files = walk(SRC_ROOT, /\.(ts|tsx|js|jsx|css|html)$/);
    expect(files.length).toBeGreaterThan(0);
    const violations: string[] = [];
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      const relative = path.relative(WEB_ROOT, file).replaceAll("\\", "/");
      if (EXTERNAL_URL.test(text)) violations.push(`${relative}: external URL`);
      if (PROTOCOL_RELATIVE_URL.test(text)) violations.push(`${relative}: protocol-relative URL`);
      for (const tracker of TRACKER_STRINGS) {
        if (text.toLowerCase().includes(tracker.toLowerCase())) {
          violations.push(`${relative}: tracker string ${tracker}`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("index.html loads only same-origin assets and is titled HomeBracket", () => {
    const html = readFileSync(INDEX_HTML, "utf8");
    expect(html).toContain("<title>HomeBracket</title>");
    expect(html).not.toMatch(EXTERNAL_URL);
    expect(html).not.toMatch(PROTOCOL_RELATIVE_URL);
    expect(html).toMatch(/<script[^>]+src="\/src\/main\.tsx"/);
    expect(html).toMatch(/<link[^>]+rel="icon"[^>]+href="\/favicon\.svg"/);
    for (const tracker of TRACKER_STRINGS) {
      expect(html.toLowerCase()).not.toContain(tracker.toLowerCase());
    }
    expect(html).not.toMatch(/<link[^>]+href=["']https?:\/\//i);
    expect(html).not.toMatch(/<script[^>]+src=["']https?:\/\//i);
  });

  it("style.css loads only local @fontsource families", () => {
    const css = readFileSync(path.join(SRC_ROOT, "style.css"), "utf8");
    expect(css).not.toMatch(EXTERNAL_URL);
    const imports = [...css.matchAll(/@import\s+(?:url\()?["']?([^"');]+)["']?\)?;/g)].map(
      (match) => match[1]!.trim(),
    );
    expect(imports.length).toBeGreaterThan(0);
    for (const target of imports) {
      expect(target.startsWith("@fontsource/"), target).toBe(true);
    }
    expect(css).not.toMatch(/url\(\s*["']?https?:/i);
  });

  it("package.json has no analytics, tracker or CDN dependencies", () => {
    const pkg = JSON.parse(readFileSync(path.join(WEB_ROOT, "package.json"), "utf8")) as {
      dependencies?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    const names = Object.keys({ ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}) });
    for (const name of names) {
      for (const banned of TRACKER_PACKAGES) {
        expect(name, name).not.toBe(banned);
      }
    }
    expect(names).toEqual(
      expect.arrayContaining([
        "react",
        "react-dom",
        "@fontsource/bangers",
        "@fontsource/space-grotesk",
        "@fontsource/jetbrains-mono",
      ]),
    );
  });

  it("built index.html (when present) has no remote asset", () => {
    const builtIndex = path.join(WEB_ROOT, "dist", "index.html");
    if (!existsSync(builtIndex)) return;
    const html = readFileSync(builtIndex, "utf8");
    expect(html).not.toMatch(EXTERNAL_URL);
    expect(html).not.toMatch(PROTOCOL_RELATIVE_URL);
  });
});
