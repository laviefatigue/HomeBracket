/**
 * Single source of truth for the plain-English cookie disclosure and the
 * /privacy notice. Both join routes import COOKIE_DISCLOSURE from here.
 */

export const COOKIE_DISCLOSURE_ID = "cookie-disclosure";
export const COOKIE_DISCLOSURE_TEST_ID = "cookie-disclosure";
export const COOKIE_DISCLOSURE_ARIA_DESCRIBEDBY = COOKIE_DISCLOSURE_ID;
export const JOIN_SUBMIT_TEST_ID = "join-submit";

export const COOKIE_DISCLOSURE = {
  id: COOKIE_DISCLOSURE_ID,
  testId: COOKIE_DISCLOSURE_TEST_ID,
  title: "Your pass: one cookie, and nothing else.",
  body:
    "HomeBracket has no logins, accounts, emails or phone numbers. When you join this event, your browser stores one random session cookie (its name starts with hb_p_) so the bracket knows which player you are: that is what lets you report your matches and come straight back after a refresh or a dropped Wi-Fi signal. That is all the cookie is for. There is no tracking, no analytics, no advertising, and nothing sent to anyone else. If you leave or clear browser cookies, this browser is disconnected from the event - ask the organizer for a one-time recovery QR if you lose your pass. When the tournament ends, your pass and its cookie stop working. You can tap Leave / Clear Pass at any time to disconnect right away. The shop may keep a local attendance list under your display name; ask the organizer to see it, or to have it forgotten.",
  link: {
    label: "How we handle your data",
    href: "/privacy",
  },
  buttonLabel: "Join event",
} as const;

/** Canonical text order: title, body, same-origin /privacy link, submit button. */
export const COOKIE_DISCLOSURE_TEXT = `${COOKIE_DISCLOSURE.title}\n\n${COOKIE_DISCLOSURE.body}\n\n${COOKIE_DISCLOSURE.link.label} -> ${COOKIE_DISCLOSURE.link.href}\n\n${COOKIE_DISCLOSURE.buttonLabel}`;

/** SHA-256 of COOKIE_DISCLOSURE_TEXT; pinned again in privacy-copy.test.ts. */
export const COOKIE_DISCLOSURE_SHA256 =
  "92c7fe3a7cb969ddf78b8c559d5cbd1edda652d010161d349a9e6af855acbd26";

/** Shown when the browser drops the session cookie (07 §3.8). No fallback identity. */
export const COOKIE_BLOCKED_MESSAGE =
  "HomeBracket keeps your pass in one session cookie, and this browser blocked it. Nothing was saved on your device. Enable cookies for this site, or ask the organizer for a counter pass.";

/** Shown on /r/:code after a 410 or for a malformed code (C10). */
export const RECOVERY_UNAVAILABLE_MESSAGE =
  "This QR has expired or was already used — ask the organizer for a fresh one.";

export const RECOVERY_CLAIM_LABEL = "Claim My Pass";
export const LEAVE_CLEAR_LABEL = "Leave / Clear Pass";

export const PRIVACY_NOTICE_ID = "privacy-notice";
export const PRIVACY_FALLBACK_CONTROLLER = "the venue running this event";

export interface PrivacyNoticeSection {
  id: string;
  heading: string;
  paragraphs: readonly string[];
}

export interface PrivacyNotice {
  id: string;
  title: string;
  controller: string;
  intro: string;
  sections: readonly PrivacyNoticeSection[];
}

function privacySections(controller: string): PrivacyNoticeSection[] {
  return [
    {
      id: "controller",
      heading: "Who is responsible",
      paragraphs: [
        `${controller} is the controller for this event. HomeBracket runs on the shop's own computer; the shop is the only party that operates it and answers questions about your data.`,
        "You do not need an account to play. Ask the organizer at the counter if you want to know what is stored about you or want it changed or removed.",
      ],
    },
    {
      id: "what-we-keep",
      heading: "What is kept and why",
      paragraphs: [
        "When you join, the bracket stores the display name you type, the tournament you entered, your pairings, match results and your place in the standings. That is what makes the bracket work.",
        "Your browser holds one strictly necessary session cookie whose name starts with hb_p_. It contains a random token that binds this browser to your place in this one event, so you can report matches and reconnect after a refresh or a dropped Wi-Fi signal. Organizers get a separate random admin cookie.",
        "The shop may keep a local attendance tally under your display name (its Regulars list) so it can recognise regulars. That list is organizer-curated; it is never built from a browser identifier.",
        "HomeBracket never asks for or stores a legal name, email address, phone number or password. It does not read or store IP addresses, User-Agent strings or browser fingerprints, and it does not use analytics, advertising or tracking.",
      ],
    },
    {
      id: "legal-bases",
      heading: "Legal bases",
      paragraphs: [
        "Running the event, pairing players, showing standings and keeping the local attendance tally rely on the shop's legitimate interest in operating a tournament the players asked to join (GDPR Art. 6(1)(f)).",
        "The one session cookie per tournament is strictly necessary to provide the service you requested, so it is exempt from consent under ePrivacy Art. 5(3) / PECR reg. 6(4). The same applies to the organizer's admin cookie.",
        "There is no consent wall, no marketing, no profiling and no automated decision-making. Nothing is sold or shared.",
      ],
    },
    {
      id: "retention",
      heading: "How long it is kept",
      paragraphs: [
        "Session credentials expire after 12 hours and are deleted when the tournament ends; one-time recovery QR codes last 5 minutes and burn when used. Admin sessions also expire after 12 hours.",
        "Completed event records are kept for 365 days by default (the organizer can shorten or lengthen this within 30 to 3650 days) and can be deleted immediately. Local attendance aliases default to 90 days of inactivity, after which they are anonymized automatically.",
        "The organizer can rename or forget an alias at any time. Forgetting replaces the name with Anonymous Player #N while keeping the bracket's ids, results and structure intact. Deleting an event removes its roster, matches, results and audit trail.",
      ],
    },
    {
      id: "rights",
      heading: "Your rights",
      paragraphs: [
        "You have the right to access your data, to correct it, to have it erased, to restrict or object to its use, and to receive a portable copy. Ask the organizer at the counter: they can export or forget your alias and event record without you having an account.",
        "You also have the right to complain to your data-protection supervisory authority. If you think the event has handled your data unfairly, you can contact them directly.",
        "Withdrawing from a Regulars tally is immediate: the organizer's Forget action stops the tally for your alias and anonymizes it. Leaving a tournament with Leave / Clear Pass disconnects this browser and revokes its session.",
      ],
    },
    {
      id: "third-parties",
      heading: "Who else sees it",
      paragraphs: [
        "No third parties receive your data. There are no analytics, trackers, advertising networks, remote fonts or external scripts; everything the page loads comes from the shop's own server.",
        "Data stays on the shop's computer. If the venue chooses to expose HomeBracket through a Cloudflare Tunnel, Cloudflare carries the traffic as a transport provider and may process transport metadata under its own terms; the event data itself is never sent anywhere else. There are no other international transfers.",
      ],
    },
    {
      id: "cookies-and-storage",
      heading: "Cookies and this browser",
      paragraphs: [
        "HomeBracket uses only the two strictly necessary cookies described above. They are HttpOnly and SameSite=Lax, are never readable by page scripts, and the participant cookie is scoped to one tournament name.",
        "No identity is kept in any other browser store. If this browser blocks cookies, joining cannot remember your pass: HomeBracket says so plainly and stops instead of falling back to another identifier.",
        "When the tournament ends, your pass and its cookie stop working. You can tap Leave / Clear Pass at any time to disconnect right away.",
      ],
    },
    {
      id: "contact",
      heading: "Contact",
      paragraphs: [
        `Ask the organizer at the counter, or contact ${controller}. That is the quickest route for any access, correction, erasure or complaint request about this event.`,
      ],
    },
  ];
}

export const PRIVACY_NOTICE: PrivacyNotice = {
  id: PRIVACY_NOTICE_ID,
  title: "How HomeBracket handles your data",
  controller: PRIVACY_FALLBACK_CONTROLLER,
  intro:
    "HomeBracket is pseudonymous by design. This notice explains what the shop keeps for an event, why, how long it stays and what you can ask us to do about it.",
  sections: privacySections(PRIVACY_FALLBACK_CONTROLLER),
};

/**
 * Build the /privacy notice with the controller name from GET /api/config
 * (settings.controller_display_name). Falls back to a plain neutral label.
 */
export function privacyNoticeFor(
  controllerDisplayName: string | null | undefined,
): PrivacyNotice {
  const name = controllerDisplayName?.trim();
  const controller = name && name.length > 0 ? name : PRIVACY_FALLBACK_CONTROLLER;
  return {
    id: PRIVACY_NOTICE_ID,
    title: PRIVACY_NOTICE.title,
    controller,
    intro: PRIVACY_NOTICE.intro,
    sections: privacySections(controller),
  };
}
