import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ApiError,
  adminLogin,
  cancelSubmit,
  createSseManager,
  getSession,
  getSessionOrNull,
  getSnapshot,
  join,
  leave,
  reportMatch,
  type ConnectionState,
  type EventSourceLike,
  type SseManager,
} from "../api";
import { applyRevisionSnapshot, type SnapshotEnvelope } from "../contracts";

class FakeEventSource implements EventSourceLike {
  static instances: FakeEventSource[] = [];
  readonly url: string;
  readyState = 0;
  closed = false;
  private listeners = new Map<string, Array<(event: MessageEvent) => void>>();

  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }

  addEventListener(type: string, listener: (event: MessageEvent) => void): void {
    const bucket = this.listeners.get(type) ?? [];
    bucket.push(listener);
    this.listeners.set(type, bucket);
  }

  emit(type: string, data?: unknown): void {
    if (type === "open") this.readyState = 1;
    const payload = data === undefined ? "" : JSON.stringify(data);
    for (const listener of [...(this.listeners.get(type) ?? [])]) {
      listener({ data: payload } as MessageEvent);
    }
  }

  close(): void {
    this.closed = true;
    this.readyState = 2;
  }

  static reset(): void {
    FakeEventSource.instances = [];
  }
}

class FakeTimers {
  private nextId = 0;
  private pending = new Map<number, { fn: () => void; delay: number }>();

  setTimeout = (fn: () => void, delay: number): unknown => {
    const id = ++this.nextId;
    this.pending.set(id, { fn, delay });
    return id;
  };

  clearTimeout = (handle: unknown): void => {
    this.pending.delete(handle as number);
  };

  delays(): number[] {
    return [...this.pending.values()].map((timer) => timer.delay);
  }

  runNext(): void {
    const first = this.pending.entries().next();
    if (first.done) throw new Error("no pending timer");
    const [id, timer] = first.value;
    this.pending.delete(id);
    timer.fn();
  }

  get size(): number {
    return this.pending.size;
  }
}

const flush = async (): Promise<void> => {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
};

function envelope(revision: number, tournamentId = "t-1"): SnapshotEnvelope {
  return { tournament_id: tournamentId, revision, snapshot: null, me: null };
}

interface HarnessOptions {
  responses?: Array<SnapshotEnvelope | Error>;
  onChange?: (path: string) => SnapshotEnvelope | Error | undefined;
}

function harness(options: HarnessOptions = {}): {
  manager: SseManager;
  timers: FakeTimers;
  calls: string[];
} {
  FakeEventSource.reset();
  const timers = new FakeTimers();
  const calls: string[] = [];
  const queue = [...(options.responses ?? [])];
  const manager = createSseManager({
    createEventSource: (url) => new FakeEventSource(url),
    fetchJson: async (path: string): Promise<unknown> => {
      calls.push(path);
      const override = options.onChange?.(path);
      const next = override ?? queue.shift() ?? envelope(0);
      if (next instanceof Error) throw next;
      return next;
    },
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
  });
  return { manager, timers, calls };
}

afterEach(() => {
  vi.unstubAllGlobals();
  FakeEventSource.reset();
});

describe("session: shared EventSource and no duplicate registration", () => {
  it("creates one EventSource per tournament and shares it across subscribers", () => {
    const { manager, timers } = harness();
    const a: number[] = [];
    const b: number[] = [];
    const subA = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => a.push(event.revision),
    });
    expect(FakeEventSource.instances).toHaveLength(1);
    const subB = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => b.push(event.revision),
    });
    // Duplicate registration reuses the same transport: no second EventSource.
    expect(FakeEventSource.instances).toHaveLength(1);
    const source = FakeEventSource.instances[0]!;
    expect(source.url).toBe("/api/t/t-1/events");

    source.emit("snapshot", envelope(4));
    expect(a).toEqual([4]);
    expect(b).toEqual([4]);

    subA.close();
    expect(source.closed).toBe(false);
    source.emit("snapshot", envelope(5));
    expect(a).toEqual([4]);
    expect(b).toEqual([4, 5]);

    subB.close();
    expect(source.closed).toBe(true);
    expect(subB.state).toBe("offline");
    expect(timers.size).toBe(0);
  });

  it("replays the latest snapshot and state to a late subscriber", () => {
    const { manager } = harness();
    const subA = manager.subscribeTournament("t-1", {});
    const source = FakeEventSource.instances[0]!;
    source.emit("snapshot", envelope(9));
    const late: number[] = [];
    const states: ConnectionState[] = [];
    const subB = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => late.push(event.revision),
      onStateChange: (state) => states.push(state),
    });
    expect(late).toEqual([9]);
    expect(states).toEqual(["offline"]);
    subA.close();
    subB.close();
  });
});

describe("session: SSE reconnect with exponential backoff and snapshot resync", () => {
  it("reconnects after 1s, re-reads the authoritative snapshot, and never opens two sources at once", async () => {
    const { manager, timers, calls } = harness({
      responses: [envelope(5), envelope(7)],
    });
    const snapshots: number[] = [];
    const states: ConnectionState[] = [];
    const subscription = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => snapshots.push(event.revision),
      onStateChange: (state) => states.push(state),
    });

    const first = FakeEventSource.instances[0]!;
    first.emit("open");
    expect(subscription.state).toBe("live");
    await flush();
    expect(calls).toEqual(["/api/t/t-1/snapshot"]);
    expect(snapshots).toEqual([5]);

    // Drop the connection. The manager closes the socket and schedules one retry.
    first.emit("error");
    first.emit("error"); // duplicate error frame must not stack timers
    expect(first.closed).toBe(true);
    expect(subscription.state).toBe("reconnecting");
    expect(timers.delays()).toEqual([1000]);
    expect(FakeEventSource.instances).toHaveLength(1);
    expect(FakeEventSource.instances.filter((source) => !source.closed)).toHaveLength(0);

    timers.runNext();
    expect(FakeEventSource.instances).toHaveLength(2);
    const second = FakeEventSource.instances[1]!;
    expect(second.url).toBe("/api/t/t-1/events");
    expect(FakeEventSource.instances.filter((source) => !source.closed)).toHaveLength(1);

    // On reconnect the snapshot is re-read authoritatively (no join/registration call).
    second.emit("open");
    expect(subscription.state).toBe("live");
    await flush();
    expect(calls).toEqual(["/api/t/t-1/snapshot", "/api/t/t-1/snapshot"]);
    expect(snapshots).toEqual([5, 7]);
    expect(states).toEqual(["offline", "live", "reconnecting", "live"]);
    subscription.close();
    expect(second.closed).toBe(true);
  });

  it("backs off 1s, 2s, 4s, 8s and caps at 8s", () => {
    const { manager, timers } = harness();
    manager.subscribeTournament("t-1", {});
    const expected = [1000, 2000, 4000, 8000, 8000];
    for (let attempt = 0; attempt < expected.length; attempt += 1) {
      const source = FakeEventSource.instances[attempt]!;
      source.emit("error");
      expect(timers.delays(), `attempt ${attempt + 1}`).toEqual([expected[attempt]]);
      timers.runNext();
    }
    expect(FakeEventSource.instances).toHaveLength(expected.length + 1);
  });

  it("resyncs on a revision gap and suppresses buffered revisions at or below the snapshot", async () => {
    const { manager, timers, calls } = harness({
      responses: [envelope(7)],
    });
    const snapshots: number[] = [];
    const revisions: number[] = [];
    const subscription = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => snapshots.push(event.revision),
      onRevision: (event) => revisions.push(event.revision),
    });
    const source = FakeEventSource.instances[0]!;
    source.emit("snapshot", envelope(5));
    expect(snapshots).toEqual([5]);

    // A lower-revision snapshot is stale and must never roll the stream back.
    source.emit("snapshot", envelope(4));
    expect(snapshots).toEqual([5]);

    // Revision 7 skips 6: instead of delivering it raw, refetch the snapshot.
    source.emit("revision", { tournament_id: "t-1", revision: 7 });
    expect(revisions).toEqual([]);
    expect(calls).toEqual(["/api/t/t-1/snapshot"]);
    await flush();
    expect(snapshots).toEqual([5, 7]);

    // Buffered/duplicate revisions <= snapshot revision are suppressed.
    source.emit("revision", { tournament_id: "t-1", revision: 6 });
    source.emit("revision", { tournament_id: "t-1", revision: 7 });
    expect(revisions).toEqual([]);

    // The next consecutive revision is delivered.
    source.emit("revision", { tournament_id: "t-1", revision: 8 });
    expect(revisions).toEqual([8]);

    // A late malformed snapshot frame refetches but cannot regress revision 8.
    source.emit("snapshot", { nope: true });
    await flush();
    expect(revisions).toEqual([8]);
    expect(snapshots).toEqual([5, 7]);

    // An equal revision refresh is accepted as authoritative (same rev, new me).
    source.emit("snapshot", envelope(8));
    expect(snapshots).toEqual([5, 7, 8]);
    expect(timers.size).toBe(0);
    subscription.close();
  });

  it("drops a stale snapshot returned by a resync fetch", async () => {
    const { manager, calls } = harness({ responses: [envelope(3)] });
    const snapshots: number[] = [];
    const revisions: number[] = [];
    const subscription = manager.subscribeTournament("t-1", {
      onSnapshot: (event) => snapshots.push(event.revision),
      onRevision: (event) => revisions.push(event.revision),
    });
    const source = FakeEventSource.instances[0]!;
    source.emit("snapshot", envelope(5));
    source.emit("revision", { tournament_id: "t-1", revision: 7 });
    expect(calls).toHaveLength(1);
    await flush();
    // The stale rev-3 snapshot never regresses the stream past rev 5.
    expect(snapshots).toEqual([5]);
    // The next consecutive revision is still delivered.
    source.emit("revision", { tournament_id: "t-1", revision: 6 });
    expect(revisions).toEqual([6]);
    subscription.close();
  });
});

describe("session: TV and admin streams", () => {
  it("subscribes to /api/tv/events and relays pinned, completion and snapshot events", async () => {
    FakeEventSource.reset();
    const timers = new FakeTimers();
    const calls: string[] = [];
    const manager = createSseManager({
      createEventSource: (url) => new FakeEventSource(url),
      fetchJson: async (path: string): Promise<unknown> => {
        calls.push(path);
        return envelope(2, "t-9");
      },
      setTimeout: timers.setTimeout,
      clearTimeout: timers.clearTimeout,
    });
    const snapshots: number[] = [];
    const pinned: Array<string | null> = [];
    const completed: number[] = [];
    const subscription = manager.subscribeTv({
      onSnapshot: (event) => snapshots.push(event.revision),
      onTvPinned: (event) => pinned.push(event.tournament_id),
      onCompleted: (event) => completed.push(event.revision),
    });
    const source = FakeEventSource.instances[0]!;
    expect(source.url).toBe("/api/tv/events");
    source.emit("open");
    await flush();
    expect(calls).toEqual(["/api/tv/snapshot"]);

    source.emit("tv_pinned", { tournament_id: "t-9", revision: 2, pinned_at: 123 });
    source.emit("tournament.completed", {
      tournament_id: "t-9",
      revision: 3,
      completed_at: 456,
    });
    source.emit("snapshot", envelope(2, "t-9"));
    expect(snapshots).toEqual([2]);
    expect(pinned).toEqual(["t-9"]);
    expect(completed).toEqual([3]);
    subscription.close();
  });

  it("subscribes to /api/admin/events and relays admin snapshots + per-tournament revisions", async () => {
    FakeEventSource.reset();
    const timers = new FakeTimers();
    const manager = createSseManager({
      createEventSource: (url) => new FakeEventSource(url),
      fetchJson: async (): Promise<unknown> => ({ tournaments: [] }),
      setTimeout: timers.setTimeout,
      clearTimeout: timers.clearTimeout,
    });
    const snapshots: number[] = [];
    const revisions: number[] = [];
    const subscription = manager.subscribeAdmin({
      onAdminSnapshot: (snapshot) => snapshots.push(snapshot.tournaments.length),
      onRevision: (event) => revisions.push(event.revision),
    });
    const source = FakeEventSource.instances[0]!;
    expect(source.url).toBe("/api/admin/events");
    source.emit("snapshot", { tournaments: [] });
    source.emit("revision", { tournament_id: "t-a", revision: 1 });
    source.emit("revision", { tournament_id: "t-a", revision: 1 });
    source.emit("revision", { tournament_id: "t-a", revision: 2 });
    expect(snapshots).toEqual([0]);
    expect(revisions).toEqual([1, 2]);
    subscription.close();
  });
});

describe("session: cookie-only HTTP client", () => {
  function fakeResponse(status: number, body: unknown): Response {
    const text = body === undefined ? "" : JSON.stringify(body);
    return {
      ok: status >= 200 && status < 300,
      status,
      text: async () => text,
      blob: async () => new Blob([text], { type: "application/json" }),
    } as unknown as Response;
  }

  it("sends join as same-origin credentialed JSON and never reads a cookie", async () => {
    const fetchMock = vi.fn(async () =>
      fakeResponse(201, {
        participant: {
          id: "p-1",
          display_name: "Pixel Wizard",
          seed: 1,
          status: "ACTIVE",
          entry_round: 1,
          joined_at: 1,
          dropped_at: null,
        },
        tournament_id: "t-1",
        session_expires_at: 2,
        already_joined: false,
      }),
    );
    vi.stubGlobal("fetch", fetchMock);

    await join("t 1", "Pixel Wizard");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/t/t%201/join");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("same-origin");
    expect(init.body).toBe(JSON.stringify({ display_name: "Pixel Wizard" }));
    const headers = init.headers as Record<string, string>;
    expect(headers["Content-Type"]).toBe("application/json");
    expect(headers).not.toHaveProperty("Authorization");
    expect(headers).not.toHaveProperty("Cookie");
  });

  it("sends empty JSON bodies for bodyless mutations such as leave", async () => {
    const fetchMock = vi.fn(async () => fakeResponse(200, { left: true }));
    vi.stubGlobal("fetch", fetchMock);
    await leave("t-1");
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/t/t-1/session/leave");
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("same-origin");
    expect(init.body).toBe("{}");
    expect((init.headers as Record<string, string>)["Content-Type"]).toBe("application/json");
  });

  it("sends no Content-Type on GET snapshot reads", async () => {
    const fetchMock = vi.fn(async () => fakeResponse(200, envelope(1)));
    vi.stubGlobal("fetch", fetchMock);
    const snapshot = await getSnapshot("t-1");
    expect(snapshot.revision).toBe(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("/api/t/t-1/snapshot");
    expect(init.method).toBe("GET");
    expect(init.credentials).toBe("same-origin");
    expect(init.body).toBeUndefined();
    expect((init.headers as Record<string, string>)["Content-Type"]).toBeUndefined();
  });

  it("types the error envelope and exposes details.revision", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        fakeResponse(409, {
          error: {
            code: "STALE_REVISION",
            message: "Revision moved",
            details: { revision: 12 },
          },
        }),
      ),
    );
    let caught: unknown;
    try {
      await reportMatch("t-1", "m-1", "WIN", 11);
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(ApiError);
    expect(ApiError.is(caught)).toBe(true);
    expect(ApiError.isCode(caught, "STALE_REVISION")).toBe(true);
    expect((caught as ApiError).status).toBe(409);
    expect((caught as ApiError).code).toBe("STALE_REVISION");
    expect((caught as ApiError).message).toBe("Revision moved");
    expect((caught as ApiError).revision).toBe(12);
  });

  it("maps 401 to join view via getSessionOrNull without any storage fallback", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        fakeResponse(401, {
          error: { code: "UNAUTHORIZED", message: "No session" },
        }),
      ),
    );
    await expect(getSession("t-1")).rejects.toMatchObject({
      status: 401,
      code: "UNAUTHORIZED",
    });
    await expect(getSessionOrNull("t-1")).resolves.toBeNull();
  });

  it("returns typed report responses and admin login uses the JSON passcode body", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        fakeResponse(200, {
          match: {
            id: "m-1",
            round_id: "r-1",
            round_number: 1,
            match_index: 0,
            table_number: 1,
            status: "PENDING_CONFIRM",
            seats: [],
            next_match_id: null,
            next_slot: null,
            winner_id: null,
            resolved_by: null,
            completed_at: null,
            submission_count: 1,
            my_submission: {
              participant_id: "p-1",
              outcome: "WIN",
              submitted_at: 3,
            },
          },
          submission: { participant_id: "p-1", outcome: "WIN", submitted_at: 3 },
          revision: 4,
        }),
      )
      .mockResolvedValueOnce(
        fakeResponse(200, { authenticated: true, expires_at: 999 }),
      )
      .mockResolvedValueOnce(
        fakeResponse(200, { match: {}, submission: {}, revision: 5 }),
      );
    vi.stubGlobal("fetch", fetchMock);

    const report = await reportMatch("t-1", "m-1", "WIN", 3);
    expect(report.match.status).toBe("PENDING_CONFIRM");
    expect(report.match.my_submission?.outcome).toBe("WIN");
    expect(report.revision).toBe(4);

    const session = await adminLogin("hunter22");
    expect(session.authenticated).toBe(true);
    const loginCall = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(loginCall[0]).toBe("/api/admin/session");
    expect(loginCall[1].body).toBe(JSON.stringify({ passcode: "hunter22" }));

    await cancelSubmit("t-1", "m-1");
    const cancelCall = fetchMock.mock.calls[2] as unknown as [string, RequestInit];
    expect(cancelCall[0]).toBe("/api/t/t-1/matches/m-1/cancel-submit");
    expect(cancelCall[1].body).toBe("{}");
  });

  it("applyRevisionSnapshot is the same monotonic guard used by the stream", () => {
    const older = envelope(3);
    const newer = envelope(6);
    expect(applyRevisionSnapshot(newer, older)).toBe(newer);
    expect(applyRevisionSnapshot(older, newer)).toBe(newer);
  });
});
