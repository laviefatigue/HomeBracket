import { useEffect, useRef } from "react";
import type { StandingRow } from "../contracts";

/**
 * Standings slide-over drawer (03-design-spec 4.4). Overlays the stage \u2014
 * it never reflows the bracket. Closed by default on /t/:id and /tv; opens
 * from the masthead toggle and auto-opens exactly once on COMPLETED. Esc
 * closes, focus is trapped while open, and the 44px close button returns
 * focus to the invoker (handled by the parent surface).
 */

export interface StandingsDrawerProps {
  rows: StandingRow[];
  open: boolean;
  onClose: () => void;
  /** Stamp the rank-1 row with THRONE when the tournament is completed. */
  completed?: boolean;
}

/** omw_pct / oomw_pct arrive as 0..1 fractions (floored at 1/3, ruling C6). */
function formatPct(value: number): string {
  if (!Number.isFinite(value)) return "\u2014";
  const percent = value <= 1 ? value * 100 : value;
  return `${(Math.round(percent * 10) / 10).toFixed(1)}%`;
}

export function StandingsDrawer({ rows, open, onClose, completed = false }: StandingsDrawerProps) {
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!open) return;
    closeRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onClose();
        return;
      }
      // Lightweight focus trap: Tab cycles inside the drawer only.
      if (event.key === "Tab" && drawerRef.current) {
        const focusables = drawerRef.current.querySelectorAll<HTMLElement>(
          'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
        );
        if (focusables.length === 0) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        const active = document.activeElement;
        const inside = active instanceof Node && drawerRef.current.contains(active);
        if (event.shiftKey && (active === first || !inside)) {
          event.preventDefault();
          (last as HTMLElement | null)?.focus();
        } else if (!event.shiftKey && (active === last || !inside)) {
          event.preventDefault();
          (first as HTMLElement | null)?.focus();
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  const ranked = [...rows].sort((a, b) => a.rank - b.rank);

  return (
    <>
      <button
        type="button"
        className="drawer-scrim"
        aria-label="Close standings overlay"
        onClick={onClose}
        style={{
          border: "none",
          borderRadius: 0,
          boxShadow: "none",
          minWidth: 0,
          minHeight: 0,
          padding: 0,
          cursor: "pointer",
        }}
      />
      <div
        ref={drawerRef}
        className="standings-drawer is-open"
        data-open="true"
        role="dialog"
        aria-modal="true"
        aria-label="Standings"
      >
        <header className="drawer__header">
          <h2 className="surface-title">Standings</h2>
          <button
            type="button"
            ref={closeRef}
            className="btn"
            onClick={onClose}
            aria-label="Close standings"
          >
            ✕
          </button>
        </header>
        <p className="eyebrow">MP · OMW% · OOMW% tiebreak order</p>
        <div className="table-plate">
          <table className="data-table standings-table">
            <caption>
              Ranked standings — record W–L, match points (Pts), OMW%, OOMW%
            </caption>
            <thead>
              <tr>
                <th scope="col">Rank</th>
                <th scope="col">Player</th>
                <th scope="col">W–L</th>
                <th scope="col">Pts</th>
                <th scope="col">OMW%</th>
                <th scope="col">OOMW%</th>
              </tr>
            </thead>
            <tbody>
              {ranked.map((row) => {
                const champion = completed && row.rank === 1;
                return (
                  <tr key={row.participant_id}>
                    <td className="mono">{row.rank}</td>
                    <td className="standings-name">
                      {row.display_name}
                      {champion ? <span className="stamp win-stamp--win"> THRONE</span> : null}
                    </td>
                    <td className="mono">
                      {row.wins}–{row.losses}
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
      </div>
    </>
  );
}
