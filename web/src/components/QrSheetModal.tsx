import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import type { RecoveryView, ServerConfigResponse } from "../contracts";
import { api } from "../api";

const RECOVERY_TTL_MS = 300_000;

function originBase(): string {
  if (typeof window === "undefined") return "";
  return window.location.origin;
}

function copyText(text: string): void {
  if (typeof navigator === "undefined") return;
  const clipboard = navigator.clipboard;
  if (clipboard && typeof clipboard.writeText === "function") {
    void clipboard.writeText(text).catch(() => undefined);
  }
}

function useDialogEscape(open: boolean, onClose: (() => void) | undefined): void {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        closeRef.current?.();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [open]);
}

export interface QrSheetModalProps {
  open: boolean;
  onClose: () => void;
  tournamentId?: string | null;
  tournamentName?: string | null;
  config?: ServerConfigResponse | null;
  onNotify?: (message: string) => void;
}

interface QrPlate {
  key: string;
  title: string;
  subtitle: string;
  src: string | null;
  url: string;
}

/**
 * Counter, event and TV QR sheet. Every QR image comes from a same-origin,
 * locally generated SVG endpoint (never a third-party QR service).
 */
export function QrSheetModal({
  open,
  onClose,
  tournamentId,
  tournamentName,
  config,
  onNotify,
}: QrSheetModalProps) {
  useDialogEscape(open, onClose);
  if (!open) return null;

  const origin = config?.public_url || originBase();
  const joinUrl = config?.join_url || `${origin}/join`;
  const tvUrl = config?.tv_url || `${origin}/tv`;
  const eventUrl = tournamentId
    ? `${origin}/t/${encodeURIComponent(tournamentId)}/join`
    : null;
  const lanLabel = config?.lan_url ?? "LAN address auto-detected by the server";
  const publicLabel = config?.public_url ?? "PUBLIC_URL not set — same origin";

  const plates: QrPlate[] = [
    {
      key: "counter",
      title: "Front Counter",
      subtitle: "Always points to the open event.",
      src: api.admin.joinQrUrl(),
      url: joinUrl,
    },
    {
      key: "event",
      title: "This Event",
      subtitle: tournamentName
        ? `${tournamentName} check-in`
        : "Pick an event.",
      src: tournamentId ? api.admin.eventJoinQrUrl(tournamentId) : null,
      url: eventUrl ?? joinUrl,
    },
    {
      key: "tv",
      title: "Shop TV",
      subtitle: "Pinned stage on the shop TV.",
      src: api.admin.tvQrUrl(),
      url: tvUrl,
    },
  ];

  function handleCopy(url: string): void {
    copyText(url);
    onNotify?.(`Copied ${url}`);
  }

  function handlePrint(): void {
    if (typeof window !== "undefined" && typeof window.print === "function") {
      window.print();
    }
  }

  return (
    <>
      <div className="modal-backdrop no-print" onClick={onClose} aria-hidden="true" />
      <section
        className="modal-sheet qr-sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby="qr-sheet-title"
        data-testid="qr-sheet"
      >
        <div className="sheet-handle no-print" aria-hidden="true" />
        <header className="section-head no-print">
          <div>
            <h2 id="qr-sheet-title" className="surface-title">
              Counter &amp; TV QR Sheet
            </h2>
            <p className="eyebrow">Local server SVG</p>
          </div>
          <button type="button" className="btn" onClick={onClose} autoFocus>
            Close
          </button>
        </header>
        <p className="regulars-note no-print">
          Generated locally — no third-party QR service.
        </p>
        <div className="chip-row no-print" aria-label="Network address indicator">
          <span className="pill pill--tv">LAN</span>
          <span className="mono">{lanLabel}</span>
          <span className="pill">PUBLIC_URL</span>
          <span className="mono">{publicLabel}</span>
        </div>
        <div className="qr-grid">
          {plates.map((plate) => (
            <article className="qr-plate" key={plate.key}>
              <h3 className="eyebrow">{plate.title}</h3>
              <p className="regulars-note">{plate.subtitle}</p>
              {plate.src ? (
                <img src={plate.src} alt={plate.url} width={220} height={220} />
              ) : (
                <p className="regulars-note">Pick an event.</p>
              )}
              <code className="qr-url">{plate.url}</code>
              <button
                type="button"
                className="btn no-print"
                onClick={() => handleCopy(plate.url)}
              >
                Copy URL
              </button>
            </article>
          ))}
        </div>
        <div className="export-bar no-print">
          <button type="button" className="btn btn-primary" onClick={handlePrint}>
            Print QR Sheet
          </button>
          <button type="button" className="btn" onClick={onClose}>
            Done
          </button>
        </div>
      </section>
    </>
  );
}

export interface RecoveryQrModalProps {
  recovery: RecoveryView;
  participantName?: string;
  inline?: boolean;
  onClose?: () => void;
  onNotify?: (message: string) => void;
  onMintReplacement?: () => void | Promise<void>;
}

/**
 * Single-use recovery / counter-check-in pass. Shows the locally generated SVG
 * plus a live 5:00 countdown; redeeming revokes the old phone session.
 */
export function RecoveryQrModal({
  recovery,
  participantName,
  inline = false,
  onClose,
  onNotify,
  onMintReplacement,
}: RecoveryQrModalProps) {
  const [now, setNow] = useState<number>(() => Date.now());
  const [minting, setMinting] = useState(false);
  const modalRef = useRef<HTMLElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [recovery.id, recovery.expires_at]);

  useDialogEscape(!inline, onClose);

  useEffect(() => {
    if (inline) return;
    const previous = document.activeElement as HTMLElement | null;
    modalRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Tab") return;
      const node = modalRef.current;
      if (!node) return;
      const focusables = node.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      );
      if (focusables.length === 0) {
        event.preventDefault();
        return;
      }
      const first = focusables[0]!;
      const last = focusables[focusables.length - 1]!;
      if (event.shiftKey) {
        if (document.activeElement === first || document.activeElement === node) {
          event.preventDefault();
          last.focus();
        }
      } else if (document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      previous?.focus?.();
    };
  }, [inline]);

  const remaining = Math.max(
    0,
    Math.min(RECOVERY_TTL_MS, recovery.expires_at - now),
  );
  const seconds = Math.ceil(remaining / 1000);
  const clock = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  const progress = Math.max(
    0,
    Math.min(100, Math.round((remaining / RECOVERY_TTL_MS) * 100)),
  );
  const expired = recovery.expires_at <= now;

  async function handleMint(): Promise<void> {
    if (!onMintReplacement || minting) return;
    setMinting(true);
    try {
      await onMintReplacement();
    } finally {
      setMinting(false);
    }
  }

  const body = (
    <div className="recovery-card" data-testid="recovery-card">
      <h2 id={inline ? "checkin-qr-title" : "recovery-qr-title"} className="surface-title">
        {participantName ? `Recovery QR — ${participantName}` : "Recovery QR"}
      </h2>
      <div
        className="qr-plate"
        role="img"
        aria-label={`Recovery QR for ${recovery.url}`}
        data-testid="recovery-qr"
        dangerouslySetInnerHTML={{ __html: recovery.svg }}
      />
      <div
        className="countdown-ring"
        role="timer"
        aria-label="Recovery QR time remaining"
        style={{ "--progress": progress } as CSSProperties}
      >
        {clock}
      </div>
      <p className="regulars-note">
        One scan — revokes the old phone session. Valid 5 min.
      </p>
      {expired && (
        <p className="field-error" role="alert">
          QR expired — mint a fresh one.
        </p>
      )}
      <code className="qr-url">{recovery.url}</code>
      <div className="export-bar">
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => {
            copyText(recovery.url);
            onNotify?.("Recovery link copied.");
          }}
        >
          Copy Recovery Link
        </button>
        {onMintReplacement && (
          <button
            type="button"
            className="btn"
            disabled={minting}
            onClick={() => void handleMint()}
          >
            Mint Replacement
          </button>
        )}
        {!inline && onClose && (
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        )}
      </div>
    </div>
  );

  if (inline) {
    return (
      <section
        aria-labelledby="checkin-qr-title"
        data-testid="checkin-qr-inline"
      >
        {body}
      </section>
    );
  }

  return (
    <>
      <div
        className="modal-backdrop"
        onClick={() => closeRef.current?.()}
        aria-hidden="true"
      />
      <section
        className="modal-sheet"
        role="dialog"
        aria-modal="true"
        aria-labelledby="recovery-qr-title"
        data-testid="recovery-modal"
        ref={modalRef}
        tabIndex={-1}
      >
        <div className="sheet-handle no-print" aria-hidden="true" />
        {body}
      </section>
    </>
  );
}

export default QrSheetModal;
