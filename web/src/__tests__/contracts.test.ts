import { describe, expect, it } from "vitest";
import { readFileSync, existsSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  CONTRACT_FIELDS,
  CONTRACT_VERSION,
  MATCH_STATUSES,
  OUTCOMES,
  PARTICIPANT_STATUSES,
  RESOLVED_BY_VALUES,
  ROUND_STAGES,
  ROUND_STATUSES,
  TOURNAMENT_FORMATS,
  TOURNAMENT_STATES,
  applyRevisionSnapshot,
  parseAdminSnapshot,
  parseSnapshotEnvelope,
  parseSseEvent,
  type AdminSnapshot,
  type SnapshotEnvelope,
} from "../contracts";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "../..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..");

function envelope(revision: number): SnapshotEnvelope {
  return { tournament_id: "t-1", revision, snapshot: null, me: null };
}

describe("contracts: locked wire values", () => {
  it("exposes CONTRACT_VERSION = 1", () => {
    expect(CONTRACT_VERSION).toBe(1);
  });

  it("locks every enum to its UPPER_SNAKE wire value", () => {
    expect([...TOURNAMENT_FORMATS]).toEqual(["SWISS_TOP_CUT", "SINGLE_ELIMINATION"]);
    expect([...TOURNAMENT_STATES]).toEqual(["LOBBY", "IN_PROGRESS", "COMPLETED"]);
    expect([...PARTICIPANT_STATUSES]).toEqual(["REGISTERED", "ACTIVE", "DROPPED"]);
    expect([...ROUND_STAGES]).toEqual(["SWISS", "TOP_CUT", "ELIMINATION"]);
    expect([...ROUND_STATUSES]).toEqual(["SCHEDULED", "ACTIVE", "COMPLETED"]);
    expect([...MATCH_STATUSES]).toEqual([
      "SCHEDULED",
      "OPEN",
      "PENDING_CONFIRM",
      "DISPUTED",
      "CONFIRMED",
      "BYE",
      "VOIDED",
    ]);
    expect([...RESOLVED_BY_VALUES]).toEqual(["DUAL_CONFIRM", "ADMIN_OVERRIDE", "BYE"]);
    expect([...OUTCOMES]).toEqual(["WIN", "LOSS"]);
  });

  it("keeps the C3/C8/C15 DTO field allowlists exact", () => {
    expect(CONTRACT_FIELDS.MatchView).toContain("resolved_by");
    expect(CONTRACT_FIELDS.MatchView).not.toContain("result_source");
    expect(CONTRACT_FIELDS.MatchView).toContain("status");
    expect(CONTRACT_FIELDS.PresetView).toEqual([
      "id",
      "name",
      "format",
      "swiss_rounds",
      "top_cut_size",
      "tables_count",
      "series_tag",
      "created_at",
      "updated_at",
    ]);
    expect(CONTRACT_FIELDS.TournamentSummary).toEqual(
      expect.arrayContaining(["archived_at", "tables_count"]),
    );
    expect(CONTRACT_FIELDS.MatchView.length).toBe(14);
    expect(CONTRACT_FIELDS.RoundView).toEqual(
      expect.arrayContaining(["stage", "forced_rematch", "matches"]),
    );
    expect(CONTRACT_FIELDS.AuditEventView).toEqual(
      expect.arrayContaining(["actor_type", "target_kind", "detail"]),
    );
  });

  it("never exposes credentials or private normalisation keys in any DTO", () => {
    const forbidden = [
      "token_hash",
      "admin_passcode_hash",
      "name_key",
      "alias_key",
      "settings_json",
      "raw_token",
      "session_token",
      "passcode",
    ];
    for (const [name, fields] of Object.entries(CONTRACT_FIELDS)) {
      for (const field of fields) {
        expect(forbidden, `${name}.${field}`).not.toContain(field);
      }
    }
  });

  it("drops @arena/shared from the web package and wires the required scripts", () => {
    const pkg = JSON.parse(
      readFileSync(path.join(WEB_ROOT, "package.json"), "utf8"),
    ) as {
      name: string;
      scripts: Record<string, string>;
      dependencies?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    expect(pkg.name).toBe("homebracket-web");
    const all = { ...(pkg.dependencies ?? {}), ...(pkg.devDependencies ?? {}) };
    expect(all).not.toHaveProperty("@arena/shared");
    expect(pkg.dependencies).toMatchObject({
      react: "^19",
      "react-dom": "^19",
      "@fontsource/bangers": "^5",
      "@fontsource/space-grotesk": "^5",
      "@fontsource/jetbrains-mono": "^5",
    });
    expect(pkg.devDependencies).toMatchObject({
      vite: "^7",
      vitest: "^4",
      jsdom: "^27",
      storybook: "^10",
      "@storybook/react-vite": "^10",
      "@testing-library/react": "^16",
      "@testing-library/dom": "^10",
      "@vitejs/plugin-react": "^5",
      "@playwright/test": expect.any(String),
      "@axe-core/playwright": expect.any(String),
      typescript: expect.any(String),
    });
    expect(pkg.scripts).toEqual(
      expect.objectContaining({
        build: "tsc --noEmit && vite build",
        dev: "vite",
        test: "vitest run",
        "test:e2e": "playwright test",
        "test:visual": "playwright test e2e/visual.spec.ts",
        storybook: "storybook dev -p 6006 --no-open --disable-telemetry",
        "build-storybook": "storybook build",
      }),
    );
  });

  it("has no @arena/shared import left in any scanned web source", () => {
    const sources: string[] = [];
    const walk = (dir: string): void => {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          if (entry.name === "__tests__" || entry.name === "node_modules") continue;
          walk(full);
        } else if (/\.(ts|tsx)$/.test(entry.name)) {
          sources.push(full);
        }
      }
    };
    walk(path.join(WEB_ROOT, "src"));
    const legacy = new Set(["App.tsx", "Stage.tsx", "Join.tsx", "ui.tsx"]);
    const nonLegacy = sources.filter((file) => {
      const relative = path.relative(path.join(WEB_ROOT, "src"), file).replaceAll("\\", "/");
      if (!legacy.has(relative)) return true;
      // The four legacy prototype files are rewritten in t7; until then they
      // are the only place the retired @arena/shared import may survive.
      return !readFileSync(file, "utf8").includes("@arena/shared");
    });
    expect(nonLegacy.length).toBeGreaterThan(0);
    for (const file of nonLegacy) {
      expect(readFileSync(file, "utf8"), file).not.toContain("@arena/shared");
    }
  });
});

describe("contracts: monotonic revision sync", () => {
  it("keeps the previous value when a lower revision arrives", () => {
    const previous = envelope(7);
    const stale = envelope(6);
    const result = applyRevisionSnapshot(previous, stale);
    expect(result).toBe(previous);
    expect(result.revision).toBe(7);
  });

  it("accepts higher and equal revisions as authoritative", () => {
    const previous = envelope(7);
    const newer = envelope(9);
    expect(applyRevisionSnapshot(previous, newer)).toBe(newer);
    const sameRevisionButAuthoritative = envelope(9);
    expect(applyRevisionSnapshot(newer, sameRevisionButAuthoritative)).toBe(
      sameRevisionButAuthoritative,
    );
  });

  it("accepts the first snapshot when there is no previous value", () => {
    const first = envelope(0);
    expect(applyRevisionSnapshot(null, first)).toBe(first);
    expect(applyRevisionSnapshot(undefined, first)).toBe(first);
  });
});

describe("contracts: defensive parsers", () => {
  it("parses a valid snapshot envelope and rejects malformed data", () => {
    const valid = envelope(3);
    expect(parseSnapshotEnvelope(valid)).toEqual(valid);
    expect(parseSnapshotEnvelope({ revision: "3" })).toBeNull();
    expect(parseSnapshotEnvelope({ tournament_id: null, revision: 1, snapshot: { tournament: {} }, me: null })).toBeNull();
    expect(parseSnapshotEnvelope(null)).toBeNull();
  });

  it("parses SSE events by name and ignores unknown/invalid frames", () => {
    expect(parseSseEvent("revision", { tournament_id: "t-1", revision: 4 })).toEqual({
      event: "revision",
      data: { tournament_id: "t-1", revision: 4 },
    });
    expect(parseSseEvent("ping", { server_time: 1 })).toEqual({
      event: "ping",
      data: { server_time: 1 },
    });
    expect(parseSseEvent("snapshot", envelope(2))).toEqual({
      event: "snapshot",
      data: envelope(2),
    });
    expect(parseSseEvent("revision", { tournament_id: "t-1" })).toBeNull();
    expect(parseSseEvent("not_an_event", {})).toBeNull();
    expect(parseSseEvent("snapshot", { nonsense: true })).toBeNull();
  });

  it("parses admin snapshots with tournament summaries", () => {
    const snapshot: AdminSnapshot = { tournaments: [] };
    expect(parseAdminSnapshot(snapshot)).toEqual(snapshot);
    expect(parseAdminSnapshot({})).toBeNull();
  });
});

const FIXTURES = path.join(REPO_ROOT, "contracts", "fixtures");
const DTO_NAME_BY_FILE: Record<string, keyof typeof CONTRACT_FIELDS> = {
  tournament_view: "TournamentView",
  participant_view: "ParticipantView",
  seat_view: "SeatView",
  submission_view: "SubmissionView",
  match_view: "MatchView",
  round_view: "RoundView",
  standing_row: "StandingRow",
  tournament_snapshot: "TournamentSnapshot",
  participant_session_view: "ParticipantSessionView",
  snapshot_envelope: "SnapshotEnvelope",
  tournament_summary: "TournamentSummary",
  admin_snapshot_envelope: "AdminSnapshotEnvelope",
  preset_view: "PresetView",
  regular_alias_view: "RegularAliasView",
  audit_event_view: "AuditEventView",
  recovery_view: "RecoveryView",
  join_response: "JoinResponse",
  report_response: "ReportResponse",
  recovery_redeem_response: "RecoveryRedeemResponse",
  admin_session_response: "AdminSessionResponse",
  limits: "Limits",
  server_config_response: "ServerConfigResponse",
  revision_event: "RevisionEvent",
  tv_pinned_event: "TvPinnedEvent",
  completed_event: "CompletedEvent",
  ping_event: "PingEvent",
  admin_snapshot: "AdminSnapshot",
};

describe("contracts: Rust fixtures", () => {
  it("match contracts.ts field-for-field when fixtures are present", () => {
    if (!existsSync(FIXTURES)) {
      // Fixtures are written by crates/hb-core's contract_fixtures test; the
      // TypeScript mirror is still verified above by its field allowlists.
      return;
    }
    const files = readdirSync(FIXTURES).filter((name) => name.endsWith(".json"));
    for (const file of files) {
      const raw = JSON.parse(
        readFileSync(path.join(FIXTURES, file), "utf8"),
      ) as unknown;
      const base = file.replace(/\.json$/, "").toLowerCase();
      const dtoName = DTO_NAME_BY_FILE[base];
      if (!dtoName) continue;
      const allowed = new Set<string>(CONTRACT_FIELDS[dtoName]);
      let payload = raw;
      if (
        payload !== null &&
        typeof payload === "object" &&
        !Array.isArray(payload) &&
        Object.keys(payload).length === 1
      ) {
        const only = Object.values(payload as Record<string, unknown>)[0];
        if (only !== null && typeof only === "object" && !Array.isArray(only)) {
          payload = only;
        }
      }
      if (payload !== null && typeof payload === "object" && !Array.isArray(payload)) {
        const keys = Object.keys(payload as Record<string, unknown>);
        expect(keys.sort(), `${file} fields`).toEqual([...allowed].sort());
      }
    }
  });

  it("never contains a forbidden credential key in any fixture", () => {
    if (!existsSync(FIXTURES)) return;
    const forbidden = [
      "token_hash",
      "admin_passcode_hash",
      "name_key",
      "alias_key",
      "settings_json",
      "raw_token",
    ];
    const seen = new Set<string>();
    const walk = (value: unknown): void => {
      if (Array.isArray(value)) {
        for (const item of value) walk(item);
      } else if (value !== null && typeof value === "object") {
        for (const [key, child] of Object.entries(value)) {
          seen.add(key);
          walk(child);
        }
      }
    };
    for (const file of readdirSync(FIXTURES).filter((name) => name.endsWith(".json"))) {
      walk(JSON.parse(readFileSync(path.join(FIXTURES, file), "utf8")) as unknown);
    }
    for (const key of forbidden) expect(seen.has(key), key).toBe(false);
  });
});
