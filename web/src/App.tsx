import { useEffect, useState } from "react";
import { AppWorkspace } from "./surfaces/AppWorkspace";
import { BracketStage } from "./surfaces/BracketStage";
import { ParticipantPass } from "./surfaces/ParticipantPass";
import { PrivacyNotice } from "./surfaces/PrivacyNotice";
import { RecoveryPage } from "./surfaces/RecoveryPage";

/**
 * Lightweight History API router for the single-binary SPA.
 *
 * Routes:
 *   /                 → AppWorkspace (organizer desk / public live bracket)
 *   /admin            → AppWorkspace with the Unlock Organizer prompt
 *   /t/:id            → AppWorkspace focused on one event
 *   /t/:id/display    → pure full-bleed cast view of that event (no admin chrome)
 *   /tv               → organizer-pinned shop TV stage
 *   /join             → front-counter participant pass (event picker)
 *   /t/:id/join       → participant pass for one tournament
 *   /r/:code          → one-time pass recovery (never consumes on mount)
 *   /privacy          → Art. 13 privacy notice
 */

export type Route =
  | { name: "workspace"; tournamentId: string | null }
  | { name: "admin" }
  | { name: "display"; tournamentId: string }
  | { name: "tv" }
  | { name: "join-counter" }
  | { name: "join-event"; tournamentId: string }
  | { name: "recovery"; code: string }
  | { name: "privacy" }
  | { name: "not-found" };

export function resolveRoute(pathname: string): Route {
  const withoutHash = pathname.split("#")[0] ?? "";
  const rawPath = withoutHash.split("?")[0] ?? "";
  let path = rawPath.trim();
  if (path.length === 0) path = "/";
  if (path.length > 1) path = path.replace(/\/+$/, "");
  if (path === "/") return { name: "workspace", tournamentId: null };
  if (path === "/tv") return { name: "tv" };
  if (path === "/admin") return { name: "admin" };
  if (path === "/join") return { name: "join-counter" };
  if (path === "/privacy") return { name: "privacy" };

  let segments: string[];
  try {
    segments = path
      .split("/")
      .filter(Boolean)
      .map((segment) => decodeURIComponent(segment));
  } catch {
    return { name: "not-found" };
  }

  if (segments.length === 2 && segments[0] === "t") {
    return { name: "workspace", tournamentId: segments[1]! };
  }
  if (segments.length === 3 && segments[0] === "t" && segments[2] === "display") {
    return { name: "display", tournamentId: segments[1]! };
  }
  if (segments.length === 3 && segments[0] === "t" && segments[2] === "join") {
    return { name: "join-event", tournamentId: segments[1]! };
  }
  if (segments.length === 2 && segments[0] === "r") {
    return { name: "recovery", code: segments[1]! };
  }
  return { name: "not-found" };
}

function currentPath(): string {
  if (typeof window === "undefined") return "/";
  return window.location.pathname || "/";
}

export interface AppProps {
  /** Test/story hook: render a route without touching window history. */
  initialPath?: string;
}

export function App({ initialPath }: AppProps = {}) {
  const [path, setPath] = useState<string>(() => initialPath ?? currentPath());

  useEffect(() => {
    const onPop = () => setPath(currentPath());
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, []);

  useEffect(() => {
    const onClick = (event: MouseEvent) => {
      if (event.defaultPrevented) return;
      if (event.button !== 0) return;
      if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return;
      }
      const target = event.target as Element | null;
      const anchor = target?.closest ? target.closest("a") : null;
      if (!anchor) return;
      const href = anchor.getAttribute("href");
      if (!href || !href.startsWith("/") || href.startsWith("//")) return;
      if (anchor.hasAttribute("download")) return;
      const anchorTarget = anchor.getAttribute("target");
      if (anchorTarget && anchorTarget !== "_self") return;
      event.preventDefault();
      if (href !== currentPath()) {
        window.history.pushState(null, "", href);
      }
      setPath(href);
      try {
        window.scrollTo(0, 0);
      } catch {
        /* scrolling is cosmetic */
      }
    };
    document.addEventListener("click", onClick);
    return () => document.removeEventListener("click", onClick);
  }, []);

  const route = resolveRoute(path);

  if (route.name === "admin") {
    return <AppWorkspace initialUnlockPrompt />;
  }
  if (route.name === "workspace") {
    return <AppWorkspace initialTournamentId={route.tournamentId} />;
  }
  // Pure cast views render their own <main>; never nest a second one.
  if (route.name === "display") {
    return <BracketStage mode="stage" tournamentId={route.tournamentId} hideChrome />;
  }
  if (route.name === "tv") {
    return <BracketStage mode="tv" />;
  }

  return (
    <main className="app-shell app-shell--pass">
      {route.name === "join-counter" ? (
        <ParticipantPass mode="counter" />
      ) : null}
      {route.name === "join-event" ? (
        <ParticipantPass mode="event" tournamentId={route.tournamentId} />
      ) : null}
      {route.name === "recovery" ? <RecoveryPage code={route.code} /> : null}
      {route.name === "privacy" ? <PrivacyNotice /> : null}
      {route.name === "not-found" ? (
        <section className="pass-card" aria-labelledby="not-found-heading">
          <span className="eyebrow">HomeBracket</span>
          <h1 id="not-found-heading" className="surface-title">
            This page isn't on the bracket
          </h1>
          <p className="pass-hint">
            Check the QR at the counter, or ask the organizer which link to
            use.
          </p>
          <a className="btn btn-primary full-width" href="/join">
            Go to front counter check-in
          </a>
          <a className="btn btn-ghost full-width" href="/tv">
            Watch the shop TV
          </a>
        </section>
      ) : null}
    </main>
  );
}

export default App;
