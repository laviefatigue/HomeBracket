import { useEffect, useRef, useState } from "react";
import type { MatchStatus, MatchView } from "../contracts";
import {
  MATCH_CARD_HEIGHTS,
  type BracketCardBox,
  type MatchTier,
} from "../layout/bracketLayout";

/**
 * Fixed-height, display-only match card for the full-bleed bracket stage
 * (HB-BAN-02 + HB-BAN-07). The outer box is locked to the tier height from
 * computeBracketLayout (188 / 158 / 128px): header strip + two seat rows +
 * a reserved status strip that EVERY state repaints without resizing.
 * Detail popovers are position:absolute overlays and never touch flow.
 * No participant or organizer action buttons live here.
 */

/** Art-bible table rotation: 1 THRONE TABLE gold, 2 CHALLENGER PIT cyan,
 *  3 PROVING GROUNDS pink, 4 OUTER ARENA purple — cycled. Ink text on every
 *  bright fill (>=4.5:1 WCAG AA); cyan and amber are fills, never text. */
export const CARD_TABLEAUS = ["gold", "cyan", "pink", "purple"] as const;
export type CardTableau = (typeof CARD_TABLEAUS)[number];

export function tableauForTable(tableNumber: number | null): CardTableau {
  if (tableNumber === null || tableNumber < 1) return "gold";
  return CARD_TABLEAUS[(tableNumber - 1) % CARD_TABLEAUS.length];
}

const HEADER_TAGS: Record<MatchStatus, { label: string; className: string }> = {
  SCHEDULED: { label: "SCHEDULED", className: "pill pill--muted" },
  OPEN: { label: "LIVE", className: "pill pill--live" },
  PENDING_CONFIRM: { label: "PENDING", className: "pill pill--reconnecting" },
  DISPUTED: { label: "DISPUTED", className: "pill pill--disputed" },
  CONFIRMED: { label: "FINAL", className: "pill pill--live" },
  BYE: { label: "BYE", className: "pill pill--gold" },
  VOIDED: { label: "VOID", className: "pill pill--muted" },
};

export interface MatchCardProps {
  match: MatchView;
  /** Position box from computeBracketLayout — applied as absolute coords. */
  box: BracketCardBox;
  tier: MatchTier;
  /** participant_id -> display name (guest casing preserved). */
  names: ReadonlyMap<string, string>;
  /** Column heading used for unpaired-slot strip copy, e.g. "SEMIFINALS". */
  columnLabel?: string;
  /** Storybook / test fixture: render the DISPUTED detail popover already open. */
  initialOpen?: boolean;
  /** Organizer click target: opens the right-hand Match Inspector instead of the inline popover. */
  onSelect?: (match: MatchView) => void;
  /** Highlight the card whose Match Inspector is currently open. */
  selected?: boolean;
}

export function MatchCard({
  match,
  box,
  tier,
  names,
  columnLabel,
  initialOpen = false,
  onSelect,
  selected = false,
}: MatchCardProps) {
  const [detailsOpen, setDetailsOpen] = useState(initialOpen);
  const cardRef = useRef<HTMLElement | null>(null);

  const unpaired = match.seats.length === 0;
  const isBye = match.status === "BYE";
  const tableau = tableauForTable(match.table_number);
  // Inline height from the layout tier wins over every class, including the
  // dashed TBD box, so all seven states keep the IDENTICAL outer pixel height.
  const height = MATCH_CARD_HEIGHTS[tier];
  const tableLabel =
    match.table_number !== null
      ? `TABLE ${match.table_number}`
      : isBye
        ? "BYE"
        : `MATCH ${match.match_index + 1}`;
  const tag = unpaired
    ? { label: "TBD", className: "pill pill--muted" }
    : HEADER_TAGS[match.status];

  useEffect(() => {
    if (!detailsOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setDetailsOpen(false);
    };
    const onPointerDown = (event: MouseEvent) => {
      const card = cardRef.current;
      if (card && event.target instanceof Node && !card.contains(event.target)) {
        setDetailsOpen(false);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [detailsOpen]);

  const nameOf = (participantId: string): string => names.get(participantId) ?? "\u2014";
  const inspectable = typeof onSelect === "function";
  const seats = [...match.seats].sort((a, b) => a.slot - b.slot);

  let seatRows: React.ReactNode = null;
  if (unpaired) {
    seatRows = null;
  } else if (isBye) {
    const byeSeat = seats[0] ?? null;
    seatRows = (
      <div className="match-card__seat is-bye">
        <span className="match-card__seat-name seat-name">
          {byeSeat ? nameOf(byeSeat.participant_id) : "\u2014"}
        </span>
        <span className="stamp win-stamp--win">BYE — AUTO WIN</span>
      </div>
    );
  } else {
    seatRows = seats.map((seat) => {
      const isWinner = match.winner_id !== null && seat.participant_id === match.winner_id;
      return (
        <div
          key={`${seat.slot}:${seat.participant_id}`}
          className={"match-card__seat" + (isWinner ? " is-winner" : "")}
        >
          <span className="match-card__seat-name seat-name">{nameOf(seat.participant_id)}</span>
          {match.status === "CONFIRMED" ? (
            isWinner ? (
              <span className="stamp win-stamp--win">WIN!</span>
            ) : (
              <span className="stamp win-stamp--loss">LOSS</span>
            )
          ) : null}
        </div>
      );
    });
  }

  function stripContent(): React.ReactNode {
    switch (match.status) {
      case "SCHEDULED":
        return (
          <span className="match-card__strip-label muted">
            {match.table_number !== null ? `TABLE ${match.table_number} \u00b7 SCHEDULED` : "SCHEDULED"}
          </span>
        );
      case "OPEN":
        return (
          <>
            <span className="pulse-dot" aria-hidden="true" />
            <span className="match-card__strip-label">IN PLAY</span>
          </>
        );
      case "PENDING_CONFIRM":
        // Amber chip per 03-design-spec 4.2; ink on amber passes AA.
        return (
          <span className="pill pill--reconnecting">
            {Math.min(match.submission_count, 2)}/2 CONFIRMED
          </span>
        );
      case "DISPUTED":
        // Pink mismatch alert badge: ink on pink is 5.1:1 (AA), never amber text.
        return (
          <>
            <span className="stamp win-stamp--loss" role="alert">MISMATCH</span>
            <span className="match-card__strip-label">ORGANIZER REVIEW</span>
          </>
        );
      case "CONFIRMED":
        return (
          <>
            <span className="pill pill--live">FINAL</span>
            {match.resolved_by === "ADMIN_OVERRIDE" ? (
              <span className="strip-override-chip">SET BY ORGANIZER</span>
            ) : (
              <span className="match-card__strip-label">{nameOf(match.winner_id ?? "")} WINS</span>
            )}
          </>
        );
      case "BYE":
        return (
          <>
            <span className="pill pill--gold">BYE</span>
            <span className="match-card__strip-label">AUTO WIN</span>
          </>
        );
      case "VOIDED":
        return <span className="match-card__strip-label muted">VOID</span>;
    }
  }

  return (
    <article
      ref={cardRef}
      className={
        "match-card" +
        " match-card--" + tier +
        (unpaired ? " match-card--tbd" : "") +
        (selected ? " is-selected" : "")
      }
      data-tier={tier}
      data-tableau={tableau}
      data-status={match.status}
      data-match-id={match.id}
      style={{
        position: "absolute",
        left: box.x,
        top: box.y,
        width: box.width,
        height,
      }}
    >
      <header className="match-card__header">
        <span>{unpaired ? (columnLabel ?? "MATCH") : tableLabel}</span>
        <span className={tag.className}>{tag.label}</span>
      </header>

      <div className="match-card__seats">{seatRows}</div>

      <footer className="match-card__strip" data-state={match.status}>
        {unpaired ? (
          <span className="match-card__strip-label muted">
            {columnLabel ?? "MATCH"} — WAITING
          </span>
        ) : (
          stripContent()
        )}
      </footer>

      {/* Whole-card detail toggle: sibling overlay button, never nested inside
          the popover, so the card stays display-only with zero flow impact. */}
      <button
        type="button"
        className="match-card__overlay"
        aria-expanded={inspectable ? selected : detailsOpen}
        aria-haspopup="dialog"
        aria-label={
          inspectable
            ? `Inspect match \u2014 ${tableLabel}`
            : `Match details \u2014 ${tableLabel}`
        }
        onClick={() => {
          if (onSelect) {
            onSelect(match);
            return;
          }
          setDetailsOpen((open) => !open);
        }}
        style={{
          position: "absolute",
          inset: 0,
          zIndex: 5,
          background: "transparent",
          border: "none",
          borderRadius: 0,
          boxShadow: "none",
          minWidth: 0,
          minHeight: 0,
          padding: 0,
          cursor: "pointer",
        }}
      />

      {detailsOpen && !inspectable && (
        <div
          id={`match-card__popover-${match.id}`}
          className="match-card__popover"
          role="dialog"
          aria-label={`Match details \u2014 ${tableLabel}`}
        >
          <div className="drawer__header">
            <span className="eyebrow">MATCH DETAILS</span>
            <button
              type="button"
              className="btn"
              onClick={() => setDetailsOpen(false)}
            >
              <span aria-hidden="true">✕</span>
              <span className="sr-only">Close details</span>
            </button>
          </div>
          <dl className="match-card__details">
            <dt>Status</dt>
            <dd>{unpaired ? "TBD \u2014 waiting for pairing" : HEADER_TAGS[match.status].label}</dd>
            <dt>Table</dt>
            <dd className="mono">{match.table_number ?? "\u2014"}</dd>
            <dt>Round</dt>
            <dd className="mono">{match.round_number}</dd>
            <dt>Players</dt>
            <dd>{seats.map((seat) => nameOf(seat.participant_id)).join(" vs ") || "\u2014"}</dd>
            <dt>Winner</dt>
            <dd>{match.winner_id ? nameOf(match.winner_id) : "\u2014"}</dd>
            <dt>Reports</dt>
            <dd className="mono">{Math.min(match.submission_count, 2)}/2</dd>
            {match.resolved_by ? (
              <>
                <dt>Resolved</dt>
                <dd>{match.resolved_by}</dd>
              </>
            ) : null}
          </dl>
        </div>
      )}
    </article>
  );
}
