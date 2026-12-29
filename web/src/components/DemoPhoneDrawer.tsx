import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import type { ParticipantView } from "../contracts";

/**
 * Demo-only Live Phone Preview drawer.
 *
 * Docked on the right edge of the demo workspace, it houses a real 390px-wide
 * live-synced join/pass iframe. Selecting a player asks the demo server to set
 * that player's phone session, then reloads the iframe so it opens as that
 * player's SSE-connected Participant Pass. "Fresh Join Screen" clears the
 * phone session and reloads the join form.
 *
 * Rendered only while the server advertises demo mode; production builds never
 * mount this component. Preview mode (Storybook / unit tests) makes zero
 * network calls.
 */
export interface DemoPhoneDrawerProps {
  tournamentId: string;
  participants: ParticipantView[];
  /** Storybook / unit-test fixture: skip demo network calls. */
  preview?: boolean;
  onClose: () => void;
  onNotify?: (message: string) => void;
}

export function DemoPhoneDrawer({
  tournamentId,
  participants,
  preview = false,
  onClose,
  onNotify,
}: DemoPhoneDrawerProps) {
  const eligible = participants.filter(
    (participant) => participant.status === "ACTIVE" || participant.status === "REGISTERED",
  );
  const [selectedPid, setSelectedPid] = useState("");
  const [iframeKey, setIframeKey] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const autoPickedRef = useRef(false);
  const firstPid = eligible[0]?.id ?? "";

  const syncSelection = useCallback(
    async (pid: string): Promise<void> => {
      setSelectedPid(pid);
      setError(null);
      setBusy(true);
      try {
        if (!preview) {
          await api.demo.setPhoneSession(tournamentId, pid || null);
        }
        setIframeKey((key) => key + 1);
      } catch (err) {
        const message =
          err instanceof Error && err.message
            ? err.message
            : "Could not switch the demo phone session.";
        setError(message);
        onNotify?.(message);
      } finally {
        setBusy(false);
      }
    },
    [onNotify, preview, tournamentId],
  );

  /* On first open, adopt the first seeded player so the laptop and the phone
     show the same live event without a manual pick. */
  useEffect(() => {
    if (autoPickedRef.current || !firstPid) return;
    autoPickedRef.current = true;
    void syncSelection(firstPid);
  }, [firstPid, syncSelection]);

  const joinPath = `/t/${encodeURIComponent(tournamentId)}/join`;

  return (
    <aside
      className="demo-phone-drawer"
      aria-label="Live phone preview"
      data-testid="demo-phone-drawer"
    >
      <header className="demo-phone-head">
        <h2 className="demo-phone-title">LIVE PHONE · 390×844</h2>
        <select
          className="demo-phone-select"
          aria-label="Demo phone player"
          value={selectedPid}
          disabled={busy}
          onChange={(event) => void syncSelection(event.target.value)}
        >
          <option value="">Fresh Join Screen</option>
          {eligible.map((participant) => (
            <option key={participant.id} value={participant.id}>
              {participant.display_name}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="btn demo-phone-icon"
          aria-label="Refresh phone preview"
          title="Refresh phone preview"
          disabled={busy}
          onClick={() => setIframeKey((key) => key + 1)}
        >
          <span aria-hidden="true">↻</span>
        </button>
        <button
          type="button"
          className="btn demo-phone-icon"
          aria-label="Close phone preview"
          title="Close phone preview"
          onClick={onClose}
        >
          <span aria-hidden="true">×</span>
        </button>
      </header>
      {error ? (
        <p className="demo-phone-error" role="alert">
          {error}
        </p>
      ) : null}
      <div className="demo-phone-bezel">
        <span className="demo-phone-notch" aria-hidden="true" />
        <iframe
          key={`${tournamentId}:${iframeKey}`}
          className="demo-phone-screen"
          src={joinPath}
          title="Live player phone preview"
          width={390}
          height={844}
        />
      </div>
    </aside>
  );
}

export default DemoPhoneDrawer;
