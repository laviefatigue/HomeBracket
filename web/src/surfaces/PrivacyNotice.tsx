import {
  PRIVACY_NOTICE,
  PRIVACY_NOTICE_ID,
  privacyNoticeFor,
} from "../copy/cookieDisclosure";

/**
 * /privacy — the same-origin Art. 13 notice from the canonical copy module.
 * Every paragraph is rendered from the module so the plain-English notice
 * the player sees is the byte-identical single source of truth.
 */

export interface PrivacyNoticeProps {
  /**
   * Optional controller display name (settings.controller_display_name from
   * GET /api/config). Undefined renders the canonical fallback notice.
   */
  controller?: string | null;
}

export function PrivacyNotice({ controller }: PrivacyNoticeProps) {
  const notice =
    controller !== undefined ? privacyNoticeFor(controller) : PRIVACY_NOTICE;

  return (
    <div className="participant-pass pass-shell privacy-shell">
      <header className="masthead masthead--minimal pass-masthead">
        <div className="masthead-left">
          <a className="brand" href="/join">
            <h1>
              HOME<span>BRACKET</span>
            </h1>
          </a>
        </div>
        <div className="masthead-right">
          <a className="btn btn-ghost privacy-back" href="/join">
            ← Back to join
          </a>
        </div>
      </header>
      <article
        className="privacy-notice"
        id={PRIVACY_NOTICE_ID}
        aria-labelledby="privacy-title"
      >
        <span className="eyebrow">Privacy notice</span>
        <h1 id="privacy-title">{notice.title}</h1>
        <p>{notice.intro}</p>
        <p className="pass-hint">Controller: {notice.controller}</p>
        {notice.sections.map((section) => (
          <section
            key={section.id}
            className="privacy-section"
            id={`privacy-${section.id}`}
            aria-labelledby={`privacy-${section.id}-heading`}
          >
            <h2 id={`privacy-${section.id}-heading`}>{section.heading}</h2>
            {section.paragraphs.map((paragraph, index) => (
              <p key={index}>{paragraph}</p>
            ))}
          </section>
        ))}
        <p className="pass-hint">
          This notice is served by the shop's own HomeBracket server and loads
          no third-party resources.
        </p>
      </article>
    </div>
  );
}

export default PrivacyNotice;
