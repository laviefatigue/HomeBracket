import { Fragment, useEffect, useState, type FormEvent } from "react";
import type {
  AdminSettings,
  RecoveryView,
  RegularAliasView,
  TournamentSummary,
} from "../contracts";
import { api, ApiError } from "../api";
import { RecoveryQrModal } from "./QrSheetModal";

const RETENTION_OPTIONS = [7, 30, 90, 180, 365] as const;

function messageFor(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error && error.message) return error.message;
  return "That action could not be completed. Try again.";
}

function plural(count: number, word: string): string {
  return count + " " + word + (count === 1 ? "" : "s");
}

/** Relative "last seen" text without storing or exposing any device identity. */
function relativeTime(ms: number, now: number): string {
  const diff = Math.max(0, now - ms);
  const minutes = Math.floor(diff / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return plural(minutes, "minute") + " ago";
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return plural(hours, "hour") + " ago";
  const days = Math.floor(hours / 24);
  if (days < 7) return plural(days, "day") + " ago";
  const weeks = Math.floor(days / 7);
  if (weeks < 5) return plural(weeks, "week") + " ago";
  const months = Math.floor(days / 30);
  if (months < 12) return plural(months, "month") + " ago";
  return plural(Math.floor(days / 365), "year") + " ago";
}

export interface RegularsCheckinRecovery {
  recovery: RecoveryView;
  participantName: string;
  inline?: boolean;
}

export interface RegularsTabProps {
  tournaments: TournamentSummary[];
  regulars: RegularAliasView[];
  settings: AdminSettings | null;
  preview?: boolean;
  activeRecovery?: RegularsCheckinRecovery | null;
  initialForgetAliasId?: string | null;
  onRefresh?: () => void | Promise<void>;
  onNotify?: (message: string) => void;
}

/**
 * Zero-PII local regulars attendance. A display alias and a count are the
 * only per-person facts kept here; no browser identity, cookie or device
 * fingerprint is ever read or written.
 */
export function RegularsTab({
  tournaments,
  regulars,
  settings,
  preview = false,
  activeRecovery = null,
  initialForgetAliasId = null,
  onRefresh,
  onNotify,
}: RegularsTabProps) {
  const [retention, setRetention] = useState<number>(
    settings?.regulars_retention_days ?? 90,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [checkinName, setCheckinName] = useState("");
  const [checkinTournamentId, setCheckinTournamentId] = useState("");
  const [recordAttendance, setRecordAttendance] = useState(true);
  const [mergeSourceId, setMergeSourceId] = useState("");
  const [mergeTargetId, setMergeTargetId] = useState("");
  const [forgetTargetId, setForgetTargetId] = useState<string | null>(
    initialForgetAliasId,
  );
  const [recovery, setRecovery] = useState<RegularsCheckinRecovery | null>(
    activeRecovery,
  );

  const activeTournaments = tournaments.filter((t) => t.state !== "COMPLETED");
  const tournamentOptionKey = activeTournaments.map((t) => t.id).join("|");

  useEffect(() => {
    if (settings?.regulars_retention_days != null) {
      setRetention(settings.regulars_retention_days);
    }
  }, [settings?.regulars_retention_days]);

  useEffect(() => {
    if (activeRecovery) setRecovery(activeRecovery);
  }, [activeRecovery]);

  useEffect(() => {
    setCheckinTournamentId((previous) => {
      if (
        previous &&
        activeTournaments.some((tournament) => tournament.id === previous)
      ) {
        return previous;
      }
      const pinned = settings?.tv_pinned_tournament_id;
      if (pinned && activeTournaments.some((tournament) => tournament.id === pinned)) {
        return pinned;
      }
      return activeTournaments[0]?.id ?? "";
    });
  }, [tournamentOptionKey, settings?.tv_pinned_tournament_id]);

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
      onNotify?.("Preview mode — no retention change was sent.");
      return;
    }
    setBusy(true);
    try {
      const next = await api.admin.patchSettings({
        regulars_retention_days: nextDays,
      });
      setRetention(next.regulars_retention_days);
      onNotify?.(
        "Regulars inactive for " +
          next.regulars_retention_days +
          " days are auto-anonymized to Anonymous Player #N — never auto-deleted.",
      );
      await onRefresh?.();
    } catch (err) {
      setError(messageFor(err));
      setRetention(settings?.regulars_retention_days ?? 90);
    } finally {
      setBusy(false);
    }
  }

  async function performCheckin(name: string): Promise<void> {
    const tournamentId = checkinTournamentId;
    if (!tournamentId) {
      setError("Pick an active tournament for counter check-in first.");
      return;
    }
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Enter the player's display name.");
      return;
    }
    if (preview) {
      onNotify?.("Preview mode — counter check-in was not sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.counterCheckin(
        tournamentId,
        trimmed,
        recordAttendance,
      );
      setRecovery({
        recovery: result.recovery,
        participantName: result.participant.display_name,
      });
      setCheckinName("");
      onNotify?.(
        "Pass minted for " +
          result.participant.display_name +
          " — the QR is valid for 5 minutes and works once.",
      );
      await onRefresh?.();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleMerge(): Promise<void> {
    if (!canMerge) return;
    if (preview) {
      onNotify?.("Preview mode — no merge was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.mergeRegulars(mergeSourceId, mergeTargetId);
      onNotify?.(
        "Merged " +
          plural(result.moved, "attendance record") +
          " into " +
          result.target.display_alias +
          ".",
      );
      setMergeSourceId("");
      setMergeTargetId("");
      await onRefresh?.();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleForget(alias: RegularAliasView): Promise<void> {
    if (preview) {
      onNotify?.("Preview mode — no forget was sent.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const result = await api.admin.forgetRegular(alias.id);
      onNotify?.(
        "Forgot — replaced with " +
          result.anon_label +
          " across the regulars tally and linked historical rosters.",
      );
      setForgetTargetId(null);
      await onRefresh?.();
    } catch (err) {
      setError(messageFor(err));
    } finally {
      setBusy(false);
    }
  }

  function handlePanelCheckin(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void performCheckin(checkinName);
  }

  return (
    <div className="admin-panel" data-testid="regulars-tab">
      <p
        className="onboarding-reminder"
        role="note"
        data-testid="regulars-privacy-badge"
      >
        Local tally only — no browser tracking. Inactive aliases auto-anonymize after {retention}d.
      </p>

      {error && (
        <p className="field-error" role="alert">
          {error}
        </p>
      )}

      <section className="plate admin-panel" aria-label="Regulars retention">
        <div className="field">
          <label htmlFor="regulars-retention">Regulars retention window</label>
          <select
            id="regulars-retention"
            value={retention}
            disabled={busy}
            onChange={(event) => void handleRetention(Number(event.target.value))}
          >
            {RETENTION_OPTIONS.map((days) => (
              <option key={days} value={days}>
                {days} days
              </option>
            ))}
          </select>
          <p className="retention-note">
            Inactive {retention}d → Anonymous Player #N. Never deleted.
          </p>
        </div>
      </section>

      <section className="plate admin-panel" aria-label="Local regulars tally">
        <div className="section-head">
          <h2 className="eyebrow">Local Regulars Tally</h2>
          <span className="pill">{rows.length} aliases</span>
        </div>
        {rows.length === 0 ? (
          <p className="empty-state">No regulars yet.</p>
        ) : (
          <div className="table-plate regulars-table-plate">
            <table className="data-table admin-table regulars-table">
              <caption className="sr-only">
                Local organizer tally — display aliases, attendance counts and
                last seen. No emails, phones, accounts or device fingerprints.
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
                  <Fragment key={alias.id}>
                    <tr>
                      <td className="display-name wrap-cell">{alias.display_alias}</td>
                      <td className="mono">{alias.attendance_count}</td>
                      <td className="wrap-cell">{relativeTime(alias.last_seen_at, now)}</td>
                      <td>
                        <div className="row-actions">
                          <button
                            type="button"
                            className="btn"
                            disabled={
                              busy ||
                              alias.anonymized_at !== null ||
                              !checkinTournamentId
                            }
                            onClick={() => void performCheckin(alias.display_alias)}
                          >
                            Check In
                          </button>
                          <button
                            type="button"
                            className="btn btn-ghost"
                            disabled={busy || alias.anonymized_at !== null}
                            onClick={() => setForgetTargetId(alias.id)}
                          >
                            Forget / Anonymize
                          </button>
                        </div>
                      </td>
                    </tr>
                    {forgetTargetId === alias.id && (
                      <tr>
                        <td colSpan={4} className="wrap-cell">
                          <div
                            className="disclosure-card"
                            role="group"
                            aria-label={
                              "Confirm forget " + alias.display_alias
                            }
                          >
                            <p>
                              <strong>
                                Forget &quot;{alias.display_alias}&quot;?
                              </strong>{" "}
                              Replaces it with Anonymous Player #N — cannot be
                              undone.
                            </p>
                            <div className="export-bar">
                              <button
                                type="button"
                                className="btn btn-danger"
                                disabled={busy}
                                onClick={() => void handleForget(alias)}
                              >
                                Confirm
                              </button>
                              <button
                                type="button"
                                className="btn"
                                disabled={busy}
                                onClick={() => setForgetTargetId(null)}
                              >
                                Cancel
                              </button>
                            </div>
                          </div>
                        </td>
                      </tr>
                    )}
                  </Fragment>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="plate admin-panel" aria-label="Merge aliases">
        <div className="section-head">
          <h3 className="eyebrow">Merge Aliases</h3>
          <span className="pill">Typos &amp; nicknames</span>
        </div>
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
            className="btn"
            disabled={!canMerge || busy}
            onClick={() => void handleMerge()}
          >
            Merge Aliases
          </button>
        </div>
      </section>

      <section className="plate admin-panel" aria-label="Counter check-in">
        <div className="section-head">
          <h3 className="eyebrow">Counter Check-In</h3>
          <span className="pill pill--gold">5-min single-use pass</span>
        </div>
        <p className="regulars-note">5-min single-use pass — signs out the old phone.</p>
        <form className="name-form" onSubmit={handlePanelCheckin}>
          <div className="field">
            <label htmlFor="checkin-tournament">Active tournament</label>
            <select
              id="checkin-tournament"
              value={checkinTournamentId}
              disabled={busy}
              onChange={(event) => setCheckinTournamentId(event.target.value)}
            >
              {activeTournaments.length === 0 && (
                <option value="">No active tournament</option>
              )}
              {activeTournaments.map((tournament) => (
                <option key={tournament.id} value={tournament.id}>
                  {tournament.name}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label htmlFor="checkin-name">Player alias</label>
            <input
              id="checkin-name"
              type="text"
              maxLength={24}
              value={checkinName}
              placeholder="Add walk-up alias..."
              onChange={(event) => setCheckinName(event.target.value)}
            />
          </div>
          <label className="series-chip check-label">
            <input
              type="checkbox"
              checked={recordAttendance}
              onChange={(event) => setRecordAttendance(event.target.checked)}
            />
            Record attendance for this alias
          </label>
          <div className="export-bar">
            <button
              type="submit"
              className="btn btn-primary"
              disabled={busy || !checkinName.trim() || !checkinTournamentId}
            >
              Counter Check-In
            </button>
          </div>
        </form>
        {recovery?.inline && (
          <RecoveryQrModal
            recovery={recovery.recovery}
            participantName={recovery.participantName}
            inline
            onNotify={onNotify}
          />
        )}
      </section>

      {recovery && !recovery.inline && (
        <RecoveryQrModal
          recovery={recovery.recovery}
          participantName={recovery.participantName}
          onNotify={onNotify}
          onClose={() => setRecovery(null)}
        />
      )}
    </div>
  );
}

export default RegularsTab;
