import { describe, expect, it } from "vitest";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../..");
const SRC_ROOT = path.join(WEB_ROOT, "src");
const DIST_ROOT = path.join(WEB_ROOT, "dist");

/** Legacy prototype files still owning banned identity storage until t7. */
const LEGACY_ALLOWLIST = new Set(["App.tsx", "Stage.tsx", "Join.tsx", "ui.tsx"]);

const BANNED_PATTERNS: Array<{ label: string; regex: RegExp }> = [
  { label: "localStorage", regex: /\blocalStorage\b/ },
  { label: "sessionStorage", regex: /\bsessionStorage\b/ },
  { label: "indexedDB", regex: /\bindexedDB\b/ },
  { label: "document.cookie", regex: /\bdocument\.cookie\b/ },
  { label: "navigator.storage", regex: /\bnavigator\.storage\b/ },
  { label: "serviceWorker", regex: /\bserviceWorker\b/ },
  { label: "Cache API caches", regex: /\bcaches\s*(\.|\[|\()/ },
  { label: "BroadcastChannel", regex: /\bBroadcastChannel\b/ },
  { label: "window.name", regex: /\bwindow\.name\b/ },
  { label: "legacy arena_device_id", regex: /arena_device_id/ },
  { label: "legacy @arena/shared import", regex: /@arena\/shared/ },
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

/**
 * Scan runtime source. The four legacy prototype files are exempt only while
 * they still import @arena/shared; once t7 rewrites them they are scanned too.
 */
function runtimeSourceFiles(): string[] {
  return walk(SRC_ROOT, /\.(ts|tsx|js|jsx)$/).filter((file) => {
    const relative = path.relative(SRC_ROOT, file).replaceAll("\\", "/");
    if (LEGACY_ALLOWLIST.has(relative)) {
      return !readFileSync(file, "utf8").includes("@arena/shared");
    }
    return true;
  });
}

describe("no browser storage or legacy identity keys in runtime source", () => {
  it("scans every new foundation module", () => {
    const scanned = runtimeSourceFiles().map((file) =>
      path.relative(SRC_ROOT, file).replaceAll("\\", "/"),
    );
    for (const required of [
      "api.ts",
      "contracts.ts",
      "copy/cookieDisclosure.ts",
      "layout/bracketLayout.ts",
    ]) {
      expect(scanned, required).toContain(required);
    }
  });

  it("finds zero banned storage, cookie or legacy-key usages", () => {
    const violations: string[] = [];
    for (const file of runtimeSourceFiles()) {
      const text = readFileSync(file, "utf8");
      for (const pattern of BANNED_PATTERNS) {
        if (pattern.regex.test(text)) {
          violations.push(`${path.relative(WEB_ROOT, file)}: ${pattern.label}`);
        }
      }
    }
    expect(violations).toEqual([]);
  });

  it("keeps fetch credentials cookie-only (same-origin) and never reads cookies", () => {
    const apiSource = readFileSync(path.join(SRC_ROOT, "api.ts"), "utf8");
    expect(apiSource).toContain('credentials: "same-origin"');
    expect(apiSource).not.toMatch(/document\.cookie/);
    expect(apiSource).not.toMatch(/withCredentials:\s*false/);
    // Browser cookie jar is the only credential carrier: no manual headers.
    expect(apiSource).not.toMatch(/headers\s*\[[^\]]*[Aa]uthorization/);
    expect(apiSource).not.toMatch(/Authorization["']?\s*:/);
    expect(apiSource).not.toMatch(/\bBearer\b/);
  });

  it("keeps no legacy storage code in the new surface directories when present", () => {
    for (const dir of ["surfaces", "components", "stage", "admin", "pass", "kit", "app"]) {
      const full = path.join(SRC_ROOT, dir);
      for (const file of walk(full, /\.(ts|tsx)$/)) {
        const text = readFileSync(file, "utf8");
        for (const pattern of BANNED_PATTERNS) {
          expect(text, `${file}: ${pattern.label}`).not.toMatch(pattern.regex);
        }
      }
    }
  });
});

describe("built output (when present)", () => {
  it("contains no legacy identity keys or browser-storage calls", () => {
    if (!existsSync(DIST_ROOT)) return;
    const files = walk(DIST_ROOT, /\.(js|html|css)$/);
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      expect(text, file).not.toContain("arena_device_id");
      expect(text, file).not.toContain("@arena/shared");
      expect(text, file).not.toMatch(/\blocalStorage\b/);
      expect(text, file).not.toMatch(/\bsessionStorage\b/);
      expect(text, file).not.toMatch(/\bdocument\.cookie\b/);
    }
  });
});
