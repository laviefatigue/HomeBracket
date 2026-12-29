import { useState } from "react";
import { ApiError, redeemRecovery } from "../api";
import {
  RECOVERY_CLAIM_LABEL,
  RECOVERY_UNAVAILABLE_MESSAGE,
} from "../copy/cookieDisclosure";

/**
 * /r/:code — one-time pass recovery.
 *
 * SECURITY INVARIANT (C10 / T5): mounting this page never calls a mutating
 * endpoint and never consumes the code. The URL is only read; the token is
 * redeemed exactly once when the player presses "Claim My Pass", which
 * POSTs /api/recovery/redeem { code }. QR previewers and link prefetchers
 * therefore cannot burn a player's pass.
 */

const RECOVERY_CODE_PATTERN = /^[A-Za-z0-9_-]{32}$/;

export type RecoveryPreviewState =
  | "confirm"
  | "unavailable"
  | "redeeming"
  | "error";

export interface RecoveryPageProps {
  code?: string | null;
  /** Storybook / unit-test fixture; its presence disables every network call. */
  previewState?: RecoveryPreviewState;
  /** Optional navigation hook; defaults to same-origin History API navigation. */
  onClaimed?: (tournamentId: string) => void;
}

type Phase = "confirm" | "redeeming" | "unavailable" | "error";

function navigateToPass(tournamentId: string): void {
  if (typeof window === "undefined") return;
  const target = `/t/${encodeURIComponent(tournamentId)}/join`;
  window.history.pushState(null, "", target);
  if (typeof PopStateEvent === "function") {
    window.dispatchEvent(new PopStateEvent("popstate"));
  } else {
    window.dispatchEvent(new Event("popstate"));
  }
}

export function RecoveryPage({ code, previewState, onClaimed }: RecoveryPageProps) {
  const preview = previewState !== undefined;
  const normalized = (code ?? "").trim();

  const [phase, setPhase] = useState<Phase>(() => {
    if (previewState === "unavailable") return "unavailable";
    if (previewState === "redeeming") return "redeeming";
    if (previewState === "error") return "error";
    if (previewState === "confirm") return "confirm";
    return RECOVERY_CODE_PATTERN.test(normalized) ? "confirm" : "unavailable";
  });
  const [message, setMessage] = useState<string | null>(null);

  const claim = async () => {
    if (phase === "redeeming" || phase === "unavailable") return;
    if (!RECOVERY_CODE_PATTERN.test(normalized)) {
      setPhase("unavailable");
      return;
    }
    setMessage(null);
    if (preview) {
      // Fixtures are inert: the Claim button never reaches the network.
      setPhase("confirm");
      return;
    }
    setPhase("redeeming");
    try {
      const result = await redeemRecovery(normalized);
      if (onClaimed) {
        onClaimed(result.tournament_id);
      } else {
        navigateToPass(result.tournament_id);
      }
    } catch (error) {
      if (
        ApiError.is(error) &&
        (error.status === 410 || error.code === "RECOVERY_UNAVAILABLE")
      ) {
        setPhase("unavailable");
      } else {
        setPhase("error");
        setMessage(
          ApiError.is(error) && error.message.trim()
            ? `Could not claim your pass right now — ${error.message.trim()}`
            : "Could not claim your pass right now — check your connection and try again.",
        );
      }
    }
  };

  return (
    <div className="recovery-page recovery-shell">
      <header className="masthead masthead--minimal pass-masthead">
        <div className="masthead-left">
          <a className="brand" href="/join">
            <h1>
              HOME<span>BRACKET</span>
            </h1>
          </a>
        </div>
        <div className="masthead-right">
          <span className="pill pill--gold">PASS RECOVERY</span>
        </div>
      </header>

      {phase === "unavailable" ? (
        <section
          className="dead-end-card"
          role="alert"
          aria-labelledby="recovery-dead-heading"
        >
          <span className="eyebrow">Recovery link</span>
          <h1 id="recovery-dead-heading">This pass link can't be claimed</h1>
          <p>{RECOVERY_UNAVAILABLE_MESSAGE}</p>
          <p className="pass-hint">Single-use · expires in 5 minutes.</p>
          <a className="btn btn-primary full-width" href="/join">
            Join from the front counter
          </a>
          <a className="btn btn-ghost full-width" href="/tv">
            See what's on the shop TV
          </a>
        </section>
      ) : (
        <section
          className="recovery-confirm-card"
          aria-labelledby="recovery-heading"
        >
          <span className="eyebrow">One-time pass recovery</span>
          <h1 id="recovery-heading">Claim your pass</h1>
          <p>
            Claim your tournament pass on this device. Your previous device will
            be disconnected.
          </p>
          {message ? (
            <p className="field-error" role="alert">
              {message}
            </p>
          ) : null}
          <button
            type="button"
            className="claim-pass btn btn-primary full-width"
            onClick={() => void claim()}
            disabled={phase === "redeeming"}
            aria-busy={phase === "redeeming"}
          >
            {phase === "redeeming" ? "Claiming…" : RECOVERY_CLAIM_LABEL}
          </button>
          <a className="btn btn-ghost full-width" href="/join">
            Back to front counter check-in
          </a>
        </section>
      )}
    </div>
  );
}

export default RecoveryPage;
