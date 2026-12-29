import { useEffect, useMemo, useState, type FormEvent } from "react";
import { api, ApiError } from "../api";
import type {
  AdminSettings,
  ParticipantView,
  PresetView,
  RecoveryView,
  RegularAliasView,
  StandingRow,
  TournamentFormat,
  TournamentSnapshot,
  TournamentSummary,
} from "../contracts";

/* ------------------------------------------------------------------ */
/* Shared helpers                                                     */
/* ------------------------------------------------------------------ */

export interface RecoveryState {
  recovery: RecoveryView;
  participantName: string;
  participantId?: string;
}

export function messageFor(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error && error.message) return error.message;
  return "That action could not be completed. Try again.";
}

export function formatLabel(format: TournamentFormat): string {
  return format === "SWISS_TOP_CUT" ? "SWISS + TOP CUT" : "SINGLE ELIMINATION";
}

function formatPct(value: number): string {
  if (!Number.isFinite(value)) return "—";
  const percent = value <= 1 ? value * 100 : value;
  return `${(Math.round(percent * 10) / 10).toFixed(1)}%`;
}

export function relativeTime(ms: number, now: number): string {
  const diff = Math.max(0, now - ms);
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min${minutes === 1 ? "" : "s"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days} day${days === 1 ? "" : "s"} ago`;
  const weeks = Math.floor(days / 7);
  if (weeks < 5) return `${weeks} week${weeks === 1 ? "" : "s"} ago`;
  const months = Math.floor(days / 30);
  if (months < 12) return `${months} month${months === 1 ? "" : "s"} ago`;
  return `${Math.floor(days / 365)} year${Math.floor(days / 365) === 1 ? "" : "s"} ago`;
}

export function previewNotice(onNotify: (message: string) => void, what: string): void {
  onNotify?.(what);
}

interface ViewCommonProps {
  preview: boolean;
  authenticated: boolean;
  onNotify: (message: string) => void;
  onRefresh: () => void | Promise<void>;
  onRecovery: (recovery: RecoveryState) => void;
}

/* ------------------------------------------------------------------ */
/* Standings                                                          */
/* ------------------------------------------------------------------ */

export interface WorkspaceStandingsProps {
  standings: StandingRow[];
  completed: boolean;
}

export function WorkspaceStandings({ standings, completed }: WorkspaceStandingsProps) {
  const rows = [...standings].sort((a, b) => a.rank - b.rank);
  return (
    <div className="workspace-view workspace-standings" data-testid="standings-view">
      <header className="workspace-view__head">
        <div>
          <p className="eyebrow">Tiebreak order · MP › OMW% › OOMW%</p>
          <h2 className="workspace-view__title">Standings</h2>
        </div>
        <span className="pill pill--gold">{rows.length} players</span>
      </header>
      {rows.length === 0 ? (
        <div className="workspace-empty" role="status">
          <p>No standings yet. They appear the moment Round 1 is shuffled.</p>
        </div>
      ) : (
        <div className="table-plate workspace-table-plate">
          <table className="data-table standings-full-table">
            <caption>
              Ranked standings — wins, losses, byes, match points, OMW% and OOMW%.
            </caption>
            <thead>
              <tr>
                <th scope="col">Rank</th>
                <th scope="col">Player</th>
                <th scope="col">Record W–L–B</th>
                <th scope="col">Match Pts</th>
                <th scope="col">OMW%</th>
                <th scope="col">OOMW%</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => {
                const champion = completed && row.rank === 1;
                return (
                  <tr key={row.participant_id} className={champion ? "is-champion" : undefined}>
                    <td className="mono">
                      {champion ? <span className="rank-medal">♛</span> : null}
                      {row.rank}
                    </td>
                    <td className="standings-name">
                      <span className="display-name">{row.display_name}</span>
                      {champion ? (
                        <span className="pill pill--gold">CHAMPION</span>
                      ) : row.status === "DROPPED" ? (
                        <span className="pill pill--muted">DROPPED</span>
                      ) : null}
                    </td>
                    <td className="mono">
                      {row.wins}–{row.losses}–{row.byes}
                    </td>
                    <td className="mono">{row.match_points}</td>
                    <td className="mono">{formatPct(row.omw_pct)}</td>
                    <td className="mono">{formatPct(row.oomw_pct)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/* ------------------------------------------------------------------ */
/* Players                                                            */
/* ------------------------------------------------------------------ */

export interface WorkspacePlayersProps extends ViewCommonProps {
  tournament: TournamentSummary | null;
  snapshot: TournamentSnapshot | null;
  onRecovery: (recovery: RecoveryState) => void;
}

export function WorkspacePlayers({
  tournament,
  snapshot,
  preview,
  authenticated,
  onNotify,
  onRefresh,
  onRecovery,
}: WorkspacePlayersProps) {
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [renameTarget, setRenameTarget] = useState<ParticipantView | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [counterOpen, setCounterOpen] = useState(false);
  const [counterName, setCounterName] = useState("");

  const participants = snapshot?.participants ?? [];
  const state = snapshot?.tournament.state ?? tournament?.state ?? "LOBBY";
  const tid = snapshot?.tournament.id ?? tournament?.id ?? null;
  const activeCount = participants.filter((p) => p.status !== "DROPPED").length;
  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const sorted = [...participants].sort((a, b) => a.seed - b.seed || a.joined_at - b.joined_at);
    return needle
      ? sorted.filter((participant) => participant.display_name.toLowerCase().includes(needle))
      : sorted;
  }, [participants, query]);

  const canEdit = authenticated && !preview;
  const canLateJoin =
    state === "LOBBY" ||
    (state === "IN_PROGRESS" &&
      (snapshot?.rounds.find((round) => round.status === "ACTIVE")?.stage ?? "SWISS") === "SWISS");

  async function run(action: () => Promise<void>, success: string): Promise<void> {
    if (!tid) return;
    if (preview) {
      onNotify("Preview mode — no roster change was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await action();
      onNotify(success);
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  function handleRenameSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (!tid || !renameTarget) return;
    const draft = renameDraft.trim();
    if (!draft) {
      setError("Enter a display name before saving.");
      return;
    }
    void run(async () => {
      await api.admin.renameParticipant(tid, renameTarget.id, draft);
      setRenameTarget(null);
    }, "Display name updated — the rename is audited.");
  }

  function handleDrop(participant: ParticipantView): void {
    if (!tid) return;
    void run(
      async () => {
        await api.admin.dropParticipant(tid, participant.id);
      },
      `${participant.display_name} dropped — sessions revoked and unconfirmed matches forfeited.`,
    );
  }

  function handleReenter(participant: ParticipantView): void {
    if (!tid) return;
    void run(
      async () => {
        await api.admin.reenterParticipant(tid, participant.id);
      },
      `${participant.display_name} re-entered — pairs from the next round.`,
    );
  }

  async function handleRecovery(participant: ParticipantView): Promise<void> {
    if (!tid) return;
    if (preview) {
      onNotify("Preview mode — no recovery QR was minted.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const issued = await api.admin.issueRecovery(tid, participant.id);
      onRecovery({
        recovery: issued.recovery,
        participantName: participant.display_name,
        participantId: participant.id,
      });
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleCounterCheckin(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (!tid) return;
    const name = counterName.trim();
    if (!name) {
      setError("Enter the player's display name.");
      return;
    }
    if (!canLateJoin) {
      setError("Counter check-in is only open in the lobby or during Swiss rounds.");
      return;
    }
    if (preview) {
      onNotify("Preview mode — no counter check-in was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.counterCheckin(tid, name, true);
      setCounterName("");
      setCounterOpen(false);
      onRecovery({
        recovery: result.recovery,
        participantName: result.participant.display_name,
        participantId: result.participant.id,
      });
      onNotify(
        `Pass minted for ${result.participant.display_name} — the QR is valid for 5 minutes and works once.`,
      );
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="workspace-view workspace-players" data-testid="players-view">
      <header className="workspace-view__head">
        <div>
          <p className="eyebrow">Roster · seeds · recovery passes</p>
          <h2 className="workspace-view__title">Players</h2>
        </div>
        <div className="workspace-view__actions">
          <label className="app-search">
            <span className="sr-only">Search players</span>
            <input
              type="search"
              aria-label="Search players"
              value={query}
              placeholder="Search players…"
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!authenticated}
            onClick={() => {
              if (!authenticated) {
                onNotify("Unlock Organizer to check in walk-ups.");
                return;
              }
              setCounterOpen(true);
            }}
          >
            + Late Join / Counter Check-In
          </button>
        </div>
      </header>

      <div className="workspace-player-stats" aria-label="Roster summary">
        <span className="pill">{activeCount} active</span>
        <span className="pill pill--gold">{participants.length} total</span>
        {state === "COMPLETED" ? <span className="pill pill--muted">COMPLETED</span> : null}
        {snapshot?.tournament.current_round ? (
          <span className="pill pill--round">
            ROUND {snapshot.tournament.current_round}/{snapshot.tournament.round_count}
          </span>
        ) : null}
      </div>

      {error ? (
        <p className="field-error" role="alert">
          {error}
        </p>
      ) : null}

      {participants.length === 0 ? (
        <div className="workspace-empty" role="status">
          <p>No players yet.</p>
        </div>
      ) : filtered.length === 0 ? (
        <div className="workspace-empty" role="status">
          <p>No player matches “{query}”.</p>
        </div>
      ) : (
        <div className="players-grid" role="list" aria-label="Player roster">
          {filtered.map((participant) => (
            <article className="player-card" role="listitem" key={participant.id}>
              <span className="player-card__seed mono" aria-hidden="true">
                {String(participant.seed).padStart(2, "0")}
              </span>
              <div className="player-card__main">
                <span className="player-card__name display-name">{participant.display_name}</span>
                <div className="chip-row">
                  {participant.status === "ACTIVE" ? (
                    <span className="pill pill--live">ACTIVE</span>
                  ) : (
                    <span className="pill pill--muted">DROPPED</span>
                  )}
                  <span className="pill">Seed {participant.seed}</span>
                  {participant.entry_round > 1 ? (
                    <span className="pill pill--gold">entry R{participant.entry_round}</span>
                  ) : null}
                </div>
                <div className="player-card__actions">
                  <button
                    type="button"
                    className="btn"
                    disabled={busy || !authenticated || participant.status !== "ACTIVE"}
                    onClick={() => {
                      if (preview) {
                        onNotify("Preview mode — no recovery QR was minted.");
                        return;
                      }
                      void handleRecovery(participant);
                    }}
                  >
                    Recovery QR
                  </button>
                  <button
                    type="button"
                    className="btn"
                    disabled={busy || !canEdit}
                    onClick={() => {
                      setRenameTarget(participant);
                      setRenameDraft(participant.display_name);
                      setError(null);
                    }}
                  >
                    Rename
                  </button>
                  {participant.status === "ACTIVE" ? (
                    <button
                      type="button"
                      className="btn btn-danger"
                      disabled={busy || !canEdit}
                      onClick={() => handleDrop(participant)}
                    >
                      Drop
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn"
                      disabled={busy || !canEdit}
                      onClick={() => handleReenter(participant)}
                    >
                      Re-enter
                    </button>
                  )}
                </div>
              </div>
            </article>
          ))}
        </div>
      )}

      {renameTarget ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setRenameTarget(null)} aria-hidden="true" />
          <div
            className="app-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="rename-player-title"
          >
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Rename player</p>
                <h3 id="rename-player-title" className="app-modal__title">
                  {renameTarget.display_name}
                </h3>
              </div>
              <button type="button" className="btn" onClick={() => setRenameTarget(null)}>
                Close
              </button>
            </header>
            <form className="app-form" onSubmit={handleRenameSubmit}>
              <div className="field">
                <label htmlFor="rename-player-input">Display name</label>
                <input
                  id="rename-player-input"
                  type="text"
                  maxLength={24}
                  value={renameDraft}
                  autoFocus
                  onChange={(event) => setRenameDraft(event.target.value)}
                />
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={busy || renameDraft.trim().length === 0}
                >
                  Save Name
                </button>
                <button type="button" className="btn" onClick={() => setRenameTarget(null)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {counterOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setCounterOpen(false)} aria-hidden="true" />
          <div
            className="app-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="counter-checkin-title"
          >
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">5-min single-use pass</p>
                <h3 id="counter-checkin-title" className="app-modal__title">
                  Counter Check-In
                </h3>
              </div>
              <button type="button" className="btn" onClick={() => setCounterOpen(false)}>
                Close
              </button>
            </header>
            <p className="regulars-note">5-min single-use pass — signs out the old phone.</p>
            <form className="app-form" onSubmit={handleCounterCheckin}>
              <div className="field">
                <label htmlFor="counter-checkin-name">Player alias</label>
                <input
                  id="counter-checkin-name"
                  type="text"
                  maxLength={24}
                  value={counterName}
                  autoFocus
                  placeholder="Player alias"
                  onChange={(event) => setCounterName(event.target.value)}
                />
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={busy || counterName.trim().length === 0}
                >
                  Mint Pass QR
                </button>
                <button type="button" className="btn" onClick={() => setCounterOpen(false)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}
    </div>
  );
}

/* ------------------------------------------------------------------ */
/* Presets                                                            */
/* ------------------------------------------------------------------ */

export interface WorkspacePresetsProps {
  presets: PresetView[];
  preview: boolean;
  authenticated: boolean;
  onNotify: (message: string) => void;
  onRefresh: () => void | Promise<void>;
  onLaunched: (tournament: TournamentSummary) => void;
  onUnlock: () => void;
}

const FORMATS: TournamentFormat[] = ["SWISS_TOP_CUT", "SINGLE_ELIMINATION"];

export function WorkspacePresets({
  presets,
  preview,
  authenticated,
  onNotify,
  onRefresh,
  onLaunched,
  onUnlock,
}: WorkspacePresetsProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<PresetView | null>(null);
  const [name, setName] = useState("");
  const [format, setFormat] = useState<TournamentFormat>("SWISS_TOP_CUT");
  const [rounds, setRounds] = useState("3");
  const [topCut, setTopCut] = useState("4");
  const [tables, setTables] = useState("");
  const [series, setSeries] = useState("");

  async function handleCreate(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Name the preset first.");
      return;
    }
    if (preview) {
      onNotify("Preview mode — no preset was created.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const cutValue = Number(topCut);
      await api.admin.createPreset({
        name: trimmed,
        format,
        ...(format === "SWISS_TOP_CUT"
          ? {
              swiss_rounds: Math.min(16, Math.max(1, Number(rounds) || 3)),
              ...(cutValue === 2 || cutValue === 4 || cutValue === 8 ? { top_cut_size: cutValue } : {}),
            }
          : {}),
        ...(tables.trim() ? { tables_count: Math.min(128, Math.max(1, Number(tables) || 1)) } : {}),
        ...(series.trim() ? { series_tag: series.trim() } : {}),
      });
      setCreateOpen(false);
      setName("");
      setTables("");
      setSeries("");
      onNotify("Preset saved — launch it in one click any game night.");
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleLaunch(preset: PresetView): Promise<void> {
    if (!authenticated) {
      onUnlock();
      return;
    }
    if (preview) {
      onNotify("Preview mode — launch was not sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await api.admin.runPreset(preset.id, {});
      onNotify(`${created.tournament.name} launched — fresh roster, ready in the lobby.`);
      await onRefresh();
      onLaunched(created.tournament);
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(preset: PresetView): Promise<void> {
    if (preview) {
      onNotify("Preview mode — no preset was deleted.");
      setDeleteTarget(null);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.admin.deletePreset(preset.id);
      setDeleteTarget(null);
      onNotify(`${preset.name} deleted.`);
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="workspace-view workspace-presets" data-testid="presets-view">
      <header className="workspace-view__head">
        <div>
          <p className="eyebrow">Reusable night formats</p>
          <h2 className="workspace-view__title">Presets</h2>
        </div>
        <button
          type="button"
          className="btn btn-primary"
          disabled={!authenticated}
          onClick={() => setCreateOpen(true)}
        >
          + New Preset
        </button>
      </header>

      {error ? (
        <p className="field-error" role="alert">
          {error}
        </p>
      ) : null}

      {presets.length === 0 ? (
        <div className="workspace-empty" role="status">
          <p>No presets yet.</p>
        </div>
      ) : (
        <div className="presets-grid" role="list" aria-label="Saved presets">
          {presets.map((preset, index) => (
            <article
              key={preset.id}
              className="preset-card preset-card--app"
              role="listitem"
              data-tableau={["gold", "cyan", "pink", "purple"][index % 4]}
            >
              <div className="preset-card__top">
                <span className="preset-card__index mono" aria-hidden="true">
                  {String(index + 1).padStart(2, "0")}
                </span>
                <div>
                  <h3 className="preset-card__name">{preset.name}</h3>
                  <p className="eyebrow">{formatLabel(preset.format)}</p>
                </div>
              </div>
              <div className="chip-row">
                <span className="pill">
                  {preset.swiss_rounds ? `${preset.swiss_rounds} ROUNDS` : "KNOCKOUT"}
                </span>
                {preset.top_cut_size ? (
                  <span className="pill pill--gold">TOP {preset.top_cut_size}</span>
                ) : null}
                {preset.tables_count ? (
                  <span className="pill">{preset.tables_count} TABLES</span>
                ) : null}
                {preset.series_tag ? <span className="pill">{preset.series_tag}</span> : null}
              </div>
              <div className="preset-card__actions">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={busy}
                  onClick={() => void handleLaunch(preset)}
                >
                  Launch Event
                </button>
                <button
                  type="button"
                  className="btn"
                  disabled={busy}
                  onClick={() => setDeleteTarget(preset)}
                >
                  Delete
                </button>
              </div>
            </article>
          ))}
        </div>
      )}

      {createOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setCreateOpen(false)} aria-hidden="true" />
          <div
            className="app-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="new-preset-title"
          >
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Reusable format</p>
                <h3 id="new-preset-title" className="app-modal__title">
                  New Preset
                </h3>
              </div>
              <button type="button" className="btn" onClick={() => setCreateOpen(false)}>
                Close
              </button>
            </header>
            <form className="app-form" onSubmit={handleCreate}>
              <div className="field">
                <label htmlFor="preset-name">Preset name</label>
                <input
                  id="preset-name"
                  type="text"
                  maxLength={32}
                  value={name}
                  autoFocus
                  placeholder="e.g. Friday Swiss Classic"
                  onChange={(event) => setName(event.target.value)}
                />
              </div>
              <div className="field">
                <label htmlFor="preset-format">Format</label>
                <div className="segmented" role="group" aria-label="Preset format">
                  {FORMATS.map((value) => (
                    <button
                      key={value}
                      type="button"
                      className={"segmented__btn" + (format === value ? " is-active" : "")}
                      aria-pressed={format === value}
                      onClick={() => setFormat(value)}
                    >
                      {formatLabel(value)}
                    </button>
                  ))}
                </div>
              </div>
              {format === "SWISS_TOP_CUT" ? (
                <div className="app-form__row">
                  <div className="field">
                    <label htmlFor="preset-rounds">Swiss rounds</label>
                    <input
                      id="preset-rounds"
                      type="number"
                      min={1}
                      max={16}
                      value={rounds}
                      onChange={(event) => setRounds(event.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label htmlFor="preset-cut">Top cut</label>
                    <select
                      id="preset-cut"
                      value={topCut}
                      onChange={(event) => setTopCut(event.target.value)}
                    >
                      <option value="0">None</option>
                      <option value="2">Top 2</option>
                      <option value="4">Top 4</option>
                      <option value="8">Top 8</option>
                    </select>
                  </div>
                </div>
              ) : null}
              <div className="app-form__row">
                <div className="field">
                  <label htmlFor="preset-tables">Tables (optional)</label>
                  <input
                    id="preset-tables"
                    type="number"
                    min={1}
                    max={128}
                    value={tables}
                    onChange={(event) => setTables(event.target.value)}
                  />
                </div>
                <div className="field">
                  <label htmlFor="preset-series">Series tag (optional)</label>
                  <input
                    id="preset-series"
                    type="text"
                    maxLength={24}
                    value={series}
                    onChange={(event) => setSeries(event.target.value)}
                  />
                </div>
              </div>
              <div className="export-bar">
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={busy || name.trim().length === 0}
                >
                  Save Preset
                </button>
                <button type="button" className="btn" onClick={() => setCreateOpen(false)}>
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {deleteTarget ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setDeleteTarget(null)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="delete-preset-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Confirm delete</p>
                <h3 id="delete-preset-title" className="app-modal__title">
                  Delete preset?
                </h3>
              </div>
            </header>
            <p className="regulars-note">
              &quot;{deleteTarget.name}&quot; — launched events keep their setup.
            </p>
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => void handleDelete(deleteTarget)}
              >
                Delete Preset
              </button>
              <button type="button" className="btn" onClick={() => setDeleteTarget(null)}>
                Cancel
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}

/* ------------------------------------------------------------------ */
/* Regulars                                                           */
/* ------------------------------------------------------------------ */

export interface WorkspaceRegularsProps {
  tournaments: TournamentSummary[];
  regulars: RegularAliasView[];
  settings: AdminSettings | null;
  preview: boolean;
  authenticated: boolean;
  initialForgetAliasId?: string | null;
  initialCounterName?: string | null;
  onNotify: (message: string) => void;
  onRefresh: () => void | Promise<void>;
  onRecovery: (recovery: RecoveryState) => void;
}

const RETENTION_OPTIONS = [7, 30, 90, 180, 365] as const;

export function WorkspaceRegulars({
  tournaments,
  regulars,
  settings,
  preview,
  authenticated,
  initialForgetAliasId = null,
  initialCounterName = null,
  onNotify,
  onRefresh,
  onRecovery,
}: WorkspaceRegularsProps) {
  const [retention, setRetention] = useState<number>(settings?.regulars_retention_days ?? 90);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [checkinTournamentId, setCheckinTournamentId] = useState("");
  const [forgetTargetId, setForgetTargetId] = useState<string | null>(initialForgetAliasId);
  const [mergeOpen, setMergeOpen] = useState(false);
  const [mergeSourceId, setMergeSourceId] = useState("");
  const [mergeTargetId, setMergeTargetId] = useState("");
  const [counterName, setCounterName] = useState(initialCounterName ?? "");

  const activeTournaments = tournaments.filter((tournament) => tournament.state !== "COMPLETED");
  const optionKey = activeTournaments.map((tournament) => tournament.id).join("|");

  useEffect(() => {
    if (settings?.regulars_retention_days != null) {
      setRetention(settings.regulars_retention_days);
    }
  }, [settings?.regulars_retention_days]);

  useEffect(() => {
    setCheckinTournamentId((previous) => {
      if (previous && activeTournaments.some((tournament) => tournament.id === previous)) {
        return previous;
      }
      const pinned = settings?.tv_pinned_tournament_id;
      if (pinned && activeTournaments.some((tournament) => tournament.id === pinned)) return pinned;
      return activeTournaments[0]?.id ?? "";
    });
  }, [optionKey, settings?.tv_pinned_tournament_id]);

  const rows = regulars.filter((alias) => alias.merged_into_id === null);
  const namedAliases = rows.filter((alias) => alias.anonymized_at === null);
  const now = Date.now();
  const canMerge =
    !!mergeSourceId &&
    !!mergeTargetId &&
    mergeSourceId !== mergeTargetId &&
    namedAliases.some((alias) => alias.id === mergeSourceId) &&
    namedAliases.some((alias) => alias.id === mergeTargetId);

  async function handleRetention(nextDays: number): Promise<void> {
    setRetention(nextDays);
    setError(null);
    if (preview) {
      onNotify("Preview mode — no retention change was sent.");
      return;
    }
    setBusy(true);
    try {
      const next = await api.admin.patchSettings({ regulars_retention_days: nextDays });
      setRetention(next.regulars_retention_days);
      onNotify(
        `Regulars inactive for ${next.regulars_retention_days} days are auto-anonymized to Anonymous Player #N — never auto-deleted.`,
      );
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
      setRetention(settings?.regulars_retention_days ?? 90);
    } finally {
      setBusy(false);
    }
  }

  async function handleCheckin(name: string): Promise<void> {
    const tournamentId = checkinTournamentId;
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Enter the player's display name.");
      return;
    }
    if (!tournamentId) {
      setError("Pick an active tournament first.");
      return;
    }
    if (preview) {
      onNotify("Preview mode — counter check-in was not sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.counterCheckin(tournamentId, trimmed, true);
      setCounterName("");
      onRecovery({
        recovery: result.recovery,
        participantName: result.participant.display_name,
        participantId: result.participant.id,
      });
      onNotify(
        `Pass minted for ${result.participant.display_name} — the QR is valid for 5 minutes and works once.`,
      );
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleMerge(): Promise<void> {
    if (!canMerge) return;
    if (preview) {
      onNotify("Preview mode — no merge was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.mergeRegulars(mergeSourceId, mergeTargetId);
      onNotify(
        `Merged ${result.moved} attendance record${result.moved === 1 ? "" : "s"} into ${result.target.display_alias}.`,
      );
      setMergeOpen(false);
      setMergeSourceId("");
      setMergeTargetId("");
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleForget(alias: RegularAliasView): Promise<void> {
    if (preview) {
      onNotify("Preview mode — no forget was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.forgetRegular(alias.id);
      onNotify(
        `Forgot — replaced with ${result.anon_label} across the regulars tally and linked historical rosters.`,
      );
      setForgetTargetId(null);
      await onRefresh();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="workspace-view workspace-regulars" data-testid="regulars-view">
      <header className="workspace-view__head workspace-regulars__head">
        <div>
          <h2 className="workspace-view__title">Regulars</h2>
        </div>
        <div className="workspace-regulars__controls">
          <label className="app-inline-field" htmlFor="regulars-retention">
            <span>Retention</span>
            <select
              id="regulars-retention"
              aria-label="Retention"
              value={retention}
              disabled={busy || !authenticated}
              onChange={(event) => void handleRetention(Number(event.target.value))}
            >
              {RETENTION_OPTIONS.map((days) => (
                <option key={days} value={days}>
                  {days} days
                </option>
              ))}
            </select>
          </label>
          <label className="app-inline-field" htmlFor="regulars-checkin-event">
            <span>Check in to</span>
            <select
              id="regulars-checkin-event"
              aria-label="Check in to"
              value={checkinTournamentId}
              disabled={busy}
              onChange={(event) => setCheckinTournamentId(event.target.value)}
            >
              {activeTournaments.length === 0 ? <option value="">No active event</option> : null}
              {activeTournaments.map((tournament) => (
                <option key={tournament.id} value={tournament.id}>
                  {tournament.name}
                </option>
              ))}
            </select>
          </label>
          <button
            type="button"
            className="btn"
            disabled={busy || !authenticated || namedAliases.length < 2}
            onClick={() => setMergeOpen(true)}
          >
            Merge Aliases
          </button>
        </div>
      </header>

      <p className="onboarding-reminder" role="note" data-testid="regulars-privacy-badge">
        Local tally only — no browser tracking. Inactive aliases auto-anonymize after {retention}d.
      </p>

      {error ? (
        <p className="field-error" role="alert">
          {error}
        </p>
      ) : null}

      <section className="regulars-checkin-bar" aria-label="Quick counter check-in">
        <label className="sr-only" htmlFor="regulars-quick-name">
          Player alias for check-in
        </label>
        <input
          id="regulars-quick-name"
          type="text"
          maxLength={24}
          value={counterName}
          placeholder="Add walk-up alias..."
          onChange={(event) => setCounterName(event.target.value)}
        />
        <button
          type="button"
          className="btn btn-primary"
          data-testid="regulars-quick-checkin"
          disabled={busy || !authenticated || !counterName.trim() || !checkinTournamentId}
          onClick={() => void handleCheckin(counterName)}
        >
          Check In
        </button>
      </section>

      <section aria-label="Local regulars tally">
        {rows.length === 0 ? (
          <div className="workspace-empty" role="status">
            <p>No regulars yet.</p>
          </div>
        ) : (
          <div className="table-plate regulars-table-plate">
            <table className="data-table admin-table regulars-table regulars-table--app">
              <caption className="sr-only">
                Local organizer tally — display aliases, attendance counts and last seen. No emails,
                phones, accounts or device fingerprints.
              </caption>
              <colgroup>
                <col className="col-alias" />
                <col className="col-attendance" />
                <col className="col-last-seen" />
                <col className="col-actions" />
              </colgroup>
              <thead>
                <tr>
                  <th scope="col">Alias</th>
                  <th scope="col">Events attended</th>
                  <th scope="col">Last seen</th>
                  <th scope="col">Actions</th>
                </tr>
              </thead>
              <tbody>
                {rows.map((alias) => (
                  <FragmentRow
                    key={alias.id}
                    alias={alias}
                    now={now}
                    busy={busy}
                    authenticated={authenticated}
                    checkinDisabled={!checkinTournamentId}
                    forgetOpen={forgetTargetId === alias.id}
                    onCheckin={() => void handleCheckin(alias.display_alias)}
                    onAskForget={() => setForgetTargetId(alias.id)}
                    onCancelForget={() => setForgetTargetId(null)}
                    onConfirmForget={() => void handleForget(alias)}
                  />
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {mergeOpen ? (
        <div className="app-modal-layer">
          <div className="modal-backdrop" onClick={() => setMergeOpen(false)} aria-hidden="true" />
          <div className="app-modal" role="dialog" aria-modal="true" aria-labelledby="merge-regulars-title">
            <header className="app-modal__head">
              <div>
                <p className="eyebrow">Typos &amp; nicknames</p>
                <h3 id="merge-regulars-title" className="app-modal__title">
                  Merge Aliases
                </h3>
              </div>
              <button type="button" className="btn" onClick={() => setMergeOpen(false)}>
                Close
              </button>
            </header>
            <p className="regulars-note">Retires a duplicate alias into one tally.</p>
            <div className="field">
              <label htmlFor="merge-source">Source alias (to retire)</label>
              <select
                id="merge-source"
                value={mergeSourceId}
                disabled={busy}
                onChange={(event) => setMergeSourceId(event.target.value)}
              >
                <option value="">Pick the duplicate…</option>
                {namedAliases.map((alias) => (
                  <option key={alias.id} value={alias.id}>
                    {alias.display_alias} ({alias.attendance_count})
                  </option>
                ))}
              </select>
            </div>
            <div className="field">
              <label htmlFor="merge-target">Target alias (kept)</label>
              <select
                id="merge-target"
                value={mergeTargetId}
                disabled={busy}
                onChange={(event) => setMergeTargetId(event.target.value)}
              >
                <option value="">Pick the alias to keep…</option>
                {namedAliases.map((alias) => (
                  <option key={alias.id} value={alias.id}>
                    {alias.display_alias} ({alias.attendance_count})
                  </option>
                ))}
              </select>
            </div>
            <div className="export-bar">
              <button
                type="button"
                className="btn btn-primary"
                disabled={!canMerge || busy}
                onClick={() => void handleMerge()}
              >
                Merge Aliases
              </button>
              <button type="button" className="btn" onClick={() => setMergeOpen(false)}>
                Cancel
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}

function FragmentRow({
  alias,
  now,
  busy,
  authenticated,
  checkinDisabled,
  forgetOpen,
  onCheckin,
  onAskForget,
  onCancelForget,
  onConfirmForget,
}: {
  alias: RegularAliasView;
  now: number;
  busy: boolean;
  authenticated: boolean;
  checkinDisabled: boolean;
  forgetOpen: boolean;
  onCheckin: () => void;
  onAskForget: () => void;
  onCancelForget: () => void;
  onConfirmForget: () => void;
}) {
  return (
    <>
      <tr>
        <td className="display-name wrap-cell">{alias.display_alias}</td>
        <td className="mono">{alias.attendance_count}</td>
        <td className="wrap-cell">{relativeTime(alias.last_seen_at, now)}</td>
        <td>
          <div className="row-actions">
            <button
              type="button"
              className="btn"
              disabled={busy || !authenticated || checkinDisabled}
              onClick={onCheckin}
            >
              Check In
            </button>
            <button
              type="button"
              className="btn btn-ghost"
              disabled={busy || !authenticated}
              onClick={onAskForget}
            >
              Forget / Anonymize
            </button>
          </div>
        </td>
      </tr>
      {forgetOpen ? (
        <tr>
          <td colSpan={4} className="wrap-cell">
            <div className="disclosure-card" role="group" aria-label={"Confirm forget " + alias.display_alias}>
              <p>
                <strong>Forget &quot;{alias.display_alias}&quot;?</strong> Replaces it with
                Anonymous Player #N — cannot be undone.
              </p>
              <div className="export-bar">
                <button
                  type="button"
                  className="btn btn-danger"
                  disabled={busy}
                  onClick={onConfirmForget}
                >
                  Confirm
                </button>
                <button type="button" className="btn" disabled={busy} onClick={onCancelForget}>
                  Cancel
                </button>
              </div>
            </div>
          </td>
        </tr>
      ) : null}
    </>
  );
}
