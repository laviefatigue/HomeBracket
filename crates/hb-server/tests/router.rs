//! Router integration tests (spec-homebracket.md Unified Test Registry, row
//! "hb-server/tests/router.rs"): join + cookie, C4 name uniqueness, SSE snapshot
//! then incremental revisions, reconnect resync, the C10 recovery shell, local
//! QR SVGs and the C14 CLI / env precedence.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use hb_core::dto::{JoinResponse, RevisionEvent, SnapshotEnvelope};
use hb_server::AppState;
use hb_server::config::{CliArgs, Config, parse_cli};
use hb_store::Store;
use serde_json::{Value, json};
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Harness (deliberately duplicated per test file)
// ---------------------------------------------------------------------------

struct TestApp {
    router: Router,
    state: Arc<AppState>,
    _dir: tempfile::TempDir,
}

fn config(
    db_path: std::path::PathBuf,
    dist: std::path::PathBuf,
    public_url: Option<&str>,
) -> Config {
    Config {
        bind_addr: "127.0.0.1:8126".parse().unwrap(),
        db_path,
        demo_mode: false,
        db_explicit: true,
        web_dist: Some(dist),
        public_url: public_url.map(str::to_string),
        admin_passcode: None,
        cookie_secure_override: None,
        trust_forwarded_proto: false,
        login_backoff_base_ms: 40,
        login_backoff_max_ms: 160,
        sse_ping_interval_ms: 60,
        sse_global_max: 256,
        sse_per_tournament_max: 128,
        sse_per_session_max: 2,
    }
}

const INDEX_HTML: &str =
    "<!doctype html><html><body><div id=root>HOMEBRACKET SHELL</div></body></html>";

async fn build(public_url: Option<&str>) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), INDEX_HTML).unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let state = AppState::new(
        Arc::new(store),
        config(dir.path().join("hb.db"), dist, public_url),
    );
    let router = hb_server::build_router(Arc::clone(&state));
    TestApp {
        router,
        state,
        _dir: dir,
    }
}

async fn send(
    app: &TestApp,
    method: &str,
    uri: &str,
    body: Option<String>,
    headers: &[(&str, &str)],
) -> Response {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    app.router
        .clone()
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap()
}

const ORIGIN: &str = "http://homebracket.test";

async fn mutate(
    app: &TestApp,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Value,
) -> Response {
    // Mutations carry THIS deployment's origin (the CSRF guard is origin-exact).
    let mut headers: Vec<(&str, &str)> = vec![
        ("content-type", "application/json"),
        (
            "origin",
            app.state.config.public_url.as_deref().unwrap_or(ORIGIN),
        ),
    ];
    if let Some(cookie) = cookie {
        headers.push(("cookie", cookie));
    }
    send(app, method, uri, Some(body.to_string()), &headers).await
}

async fn get_with(app: &TestApp, uri: &str, headers: &[(&str, &str)]) -> Response {
    send(app, "GET", uri, None, headers).await
}

async fn bytes_of(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&bytes_of(response).await).expect("response body is JSON")
}

fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().trim().to_string()
}

fn first_set_cookie(response: &Response) -> String {
    response
        .headers()
        .get("set-cookie")
        .expect("Set-Cookie header present")
        .to_str()
        .unwrap()
        .to_string()
}

async fn login_admin(app: &TestApp) -> String {
    let response = mutate(
        app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    cookie_pair(&first_set_cookie(&response))
}

async fn create_event(app: &TestApp, name: &str) -> String {
    let admin = login_admin(app).await;
    let response = mutate(
        app,
        "POST",
        "/api/admin/tournaments",
        Some(&admin),
        json!({ "name": name }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_of(response).await["tournament"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

struct Player {
    cookie: String,
    pid: String,
}

async fn join(app: &TestApp, tid: &str, name: &str) -> Response {
    mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": name }),
    )
    .await
}

async fn join_player(app: &TestApp, tid: &str, name: &str) -> Player {
    let response = join(app, tid, name).await;
    assert_eq!(response.status(), StatusCode::CREATED, "join {name}");
    let set_cookie = first_set_cookie(&response);
    let body = json_of(response).await;
    Player {
        cookie: cookie_pair(&set_cookie),
        pid: body["participant"]["id"].as_str().unwrap().to_string(),
    }
}

/// Collect SSE frames for up to `window`.
async fn frames(
    stream: &mut (impl futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
    window: std::time::Duration,
) -> Vec<String> {
    use futures_util::StreamExt;
    let deadline = tokio::time::Instant::now() + window;
    let mut buffer = String::new();
    while let Some(left) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        match tokio::time::timeout(left, stream.next()).await {
            Ok(Some(Ok(chunk))) => buffer.push_str(&String::from_utf8_lossy(&chunk)),
            _ => break,
        }
    }
    buffer
        .split("\n\n")
        .filter(|f| !f.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn event_name(frame: &str) -> &str {
    frame
        .lines()
        .find_map(|l| l.strip_prefix("event: "))
        .unwrap_or("")
}

fn event_data(frame: &str) -> Value {
    serde_json::from_str(
        &frame
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .collect::<String>(),
    )
    .unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------
// AC-N2 - join creates a session and sets exactly one cookie
// ---------------------------------------------------------------------------

#[tokio::test]
async fn join_creates_session_and_sets_cookie() {
    let app = build(Some(ORIGIN)).await;
    let tid = create_event(&app, "Router Cup").await;
    let response = join(&app, &tid, "Ada Lovelace").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let set_cookie = first_set_cookie(&response);
    assert!(
        set_cookie.starts_with(&format!("hb_p_{tid}=")),
        "{set_cookie}"
    );
    assert_eq!(
        response.headers().get_all("set-cookie").iter().count(),
        1,
        "exactly one cookie per tournament"
    );
    let body = bytes_of(response).await;
    // The body IS the JoinResponse contract (B18): field-for-field with the fixture.
    let parsed: JoinResponse = serde_json::from_slice(&body).expect("JoinResponse parses");
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../contracts/fixtures/JoinResponse.json"
    ))
    .unwrap();
    let mut keys: Vec<String> = serde_json::from_slice::<Value>(&body)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    let mut fixture_keys: Vec<String> = fixture.as_object().unwrap().keys().cloned().collect();
    fixture_keys.sort();
    assert_eq!(
        keys, fixture_keys,
        "JoinResponse fields match the committed fixture"
    );
    assert_eq!(parsed.participant.display_name, "Ada Lovelace");
    assert_eq!(parsed.participant.seed, 1);
    assert_eq!(
        parsed.participant.status,
        hb_core::domain::ParticipantStatus::Active,
        "B1: ACTIVE immediately"
    );
    assert_eq!(parsed.participant.entry_round, 1);
    assert_eq!(parsed.tournament_id, tid);
    assert!(!parsed.already_joined);
    assert!(parsed.session_expires_at > app.state.store.now_ms());
    // The cookie is a 256-bit token whose SHA-256 digest is the only thing at rest;
    // the liveness probe (the same digest lookup the SSE stream uses, B8) resolves it.
    let raw = parsed_cookie_token(&set_cookie);
    assert_eq!(raw.len(), 43);
    let digest = {
        use sha2::Digest as _;
        hex::encode(sha2::Sha256::digest(raw.as_bytes()))
    };
    assert_eq!(digest.len(), 64);
    let live = app
        .state
        .store
        .participant_session_is_live(&tid, &raw)
        .expect("probe");
    assert_eq!(
        live.map(|(pid, _)| pid.as_str().to_string()),
        Some(parsed.participant.id.clone()),
        "the cookie resolves to its live session"
    );
    assert!(
        app.state
            .store
            .participant_session_is_live(&tid, &digest)
            .unwrap()
            .is_none(),
        "a digest is not a token"
    );
    // The cookie authenticates: ParticipantSessionView, and the roster grew by one.
    let session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", cookie_pair(&set_cookie).as_str())],
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    let session = json_of(session).await;
    assert_eq!(session["participant"]["id"], parsed.participant.id);
    assert_eq!(session["bye"], false);
    assert_eq!(session["current_match"], Value::Null, "no round yet");
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    assert_eq!(snapshot["revision"], 1, "join is one public mutation");
    assert_eq!(
        snapshot["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // A second join gets the next seed and a distinct cookie.
    let second = join_player(&app, &tid, "Bo").await;
    assert_ne!(second.cookie, cookie_pair(&set_cookie));
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    assert_eq!(snapshot["snapshot"]["participants"][1]["seed"], 2);
}

fn parsed_cookie_token(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .unwrap()
        .split('=')
        .nth(1)
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------
// C4 - display names are unique among active participants (case-insensitive)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn join_rejects_taken_active_name() {
    let app = build(Some(ORIGIN)).await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, "Names Cup").await;
    let ada = join_player(&app, &tid, "Zelda").await;
    for taken in ["zelda", "ZELDA", "  Zelda "] {
        let response = join(&app, &tid, taken).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "{taken:?}");
        assert_eq!(json_of(response).await["error"]["code"], "NAME_TAKEN");
    }
    // Nothing was written by the refusals.
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    assert_eq!(
        snapshot["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(snapshot["revision"], 1);
    // LEAVE does not free the name (B12): the roster row stays ACTIVE.
    let left = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/session/leave"),
        Some(&ada.cookie),
        json!({}),
    )
    .await;
    assert_eq!(json_of(left).await["left"], true);
    assert_eq!(
        join(&app, &tid, "Zelda").await.status(),
        StatusCode::CONFLICT,
        "leave keeps the name taken"
    );
    // An organizer DROP frees it: a dropped participant's name can be reused.
    let dropped = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/participants/{}/drop", ada.pid),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(dropped.status(), StatusCode::OK);
    let reborn = join_player(&app, &tid, "zelda").await;
    assert_ne!(reborn.pid, ada.pid, "a fresh participant row");
    assert_ne!(reborn.cookie, ada.cookie);
    // The old cookie is dead (drop purges credentials) and cleared on reload (B8).
    let stale = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);
    assert!(first_set_cookie(&stale).contains("Max-Age=0"));
}

// ---------------------------------------------------------------------------
// AC-N3 - every stream opens with a snapshot, then incremental revisions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sse_snapshot_then_incremental_revisions() {
    let app = build(Some(ORIGIN)).await;
    let tid = create_event(&app, "Stream Cup").await;
    let response = get_with(&app, &format!("/api/t/{tid}/events"), &[]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let mut stream = response.into_body().into_data_stream();
    // First frame: the authoritative snapshot (typed as SnapshotEnvelope, B18).
    let opening = frames(&mut stream, std::time::Duration::from_millis(200)).await;
    assert_eq!(event_name(&opening[0]), "snapshot", "snapshot on connect");
    let envelope: SnapshotEnvelope =
        serde_json::from_value(event_data(&opening[0])).expect("SnapshotEnvelope");
    assert_eq!(envelope.tournament_id.as_deref(), Some(tid.as_str()));
    assert_eq!(envelope.revision, 0);
    assert!(envelope.me.is_none(), "anonymous viewer");
    assert_eq!(envelope.snapshot.as_ref().unwrap().participants.len(), 0);
    // A join is one public mutation: exactly one revision frame (+ snapshot) follows.
    let _ada = join_player(&app, &tid, "Ada").await;
    let after_join = frames(&mut stream, std::time::Duration::from_millis(300)).await;
    let names: Vec<&str> = after_join.iter().map(|f| event_name(f)).collect();
    assert!(names.contains(&"revision"), "{names:?}");
    assert_eq!(
        names.iter().filter(|n| **n == "revision").count(),
        1,
        "one revision per mutation: {names:?}"
    );
    let revision: RevisionEvent = serde_json::from_value(event_data(
        after_join
            .iter()
            .find(|f| event_name(f) == "revision")
            .unwrap(),
    ))
    .expect("RevisionEvent");
    assert_eq!(revision.tournament_id, tid);
    assert_eq!(revision.revision, 1, "strictly monotonic: 0 -> 1");
    let snap = after_join
        .iter()
        .filter(|f| event_name(f) == "snapshot")
        .last()
        .expect("snapshot follows the revision");
    let envelope: SnapshotEnvelope = serde_json::from_value(event_data(snap)).unwrap();
    assert_eq!(envelope.revision, 1);
    assert_eq!(envelope.snapshot.unwrap().participants.len(), 1);
    // A second mutation: revision 2.
    let _bo = join_player(&app, &tid, "Bo").await;
    let more = frames(&mut stream, std::time::Duration::from_millis(300)).await;
    let revision: RevisionEvent = serde_json::from_value(event_data(
        more.iter().find(|f| event_name(f) == "revision").unwrap(),
    ))
    .unwrap();
    assert_eq!(revision.revision, 2);
    // Pings keep the stream alive.
    let pings = frames(&mut stream, std::time::Duration::from_millis(220)).await;
    assert!(
        pings.iter().any(|f| event_name(f) == "ping"),
        "keepalive ping: {pings:?}"
    );
    // No frame ever carried a secret field.
    for frame in opening
        .iter()
        .chain(after_join.iter())
        .chain(more.iter())
        .chain(pings.iter())
    {
        assert!(
            !frame.contains("token_hash") && !frame.contains("name_key"),
            "{frame}"
        );
    }
}

// ---------------------------------------------------------------------------
// AC-R6 - reconnect resyncs from the snapshot with no lost updates
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sse_reconnect_snapshot_resync() {
    let app = build(Some(ORIGIN)).await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, "Reconnect Cup").await;
    let ada = join_player(&app, &tid, "Ada").await;
    let response = get_with(
        &app,
        &format!("/api/t/{tid}/events"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    let mut stream = response.into_body().into_data_stream();
    let first = frames(&mut stream, std::time::Duration::from_millis(200)).await;
    let envelope: SnapshotEnvelope = serde_json::from_value(event_data(&first[0])).unwrap();
    assert_eq!(envelope.revision, 1);
    assert!(envelope.me.is_some(), "Ada sees her me block");
    // The connection drops (the response is dropped outright).
    drop(stream);
    // Two mutations happen while disconnected: revisions 2 and 3.
    let _bo = join_player(&app, &tid, "Bo").await;
    let _cy = join_player(&app, &tid, "Cy").await;
    let rename = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/tournaments/{tid}/participants/{}", ada.pid),
        Some(&admin),
        json!({ "display_name": "Ada Marie" }),
    )
    .await;
    assert_eq!(rename.status(), StatusCode::OK);
    // Reconnect: the opening snapshot carries the CURRENT revision - nothing lost.
    let response = get_with(
        &app,
        &format!("/api/t/{tid}/events"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let reconnected = frames(&mut stream, std::time::Duration::from_millis(200)).await;
    assert_eq!(
        event_name(&reconnected[0]),
        "snapshot",
        "every connect starts with a snapshot"
    );
    let envelope: SnapshotEnvelope = serde_json::from_value(event_data(&reconnected[0])).unwrap();
    assert_eq!(
        envelope.revision, 4,
        "2 joins + 1 rename after the initial join: revision continuity"
    );
    assert_eq!(
        envelope.me.as_ref().unwrap().participant.display_name,
        "Ada Marie",
        "the me block reflects the rename"
    );
    // No duplicate registration: the roster holds three participants, each once.
    let participants = envelope.snapshot.unwrap().participants;
    assert_eq!(participants.len(), 3);
    let mut ids: Vec<&str> = participants.iter().map(|p| p.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    // The stream stays in sync afterwards.
    let _dee = join_player(&app, &tid, "Dee").await;
    let live = frames(&mut stream, std::time::Duration::from_millis(300)).await;
    let revision: RevisionEvent = serde_json::from_value(event_data(
        live.iter()
            .find(|f| event_name(f) == "revision")
            .expect("live revision"),
    ))
    .unwrap();
    assert_eq!(revision.revision, 5);
}

// ---------------------------------------------------------------------------
// C10 / AC-R3 - GET /r/:code serves the SPA shell and never reads the token
// ---------------------------------------------------------------------------

#[tokio::test]
async fn recovery_get_serves_spa_shell_and_never_reads_token() {
    let app = build(Some(ORIGIN)).await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, "Recovery Cup").await;
    let ada = join_player(&app, &tid, "Ada").await;
    let issued = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/recovery",
            ada.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(issued.status(), StatusCode::OK);
    let recovery = json_of(issued).await["recovery"].clone();
    assert_eq!(
        recovery["url"],
        format!("{ORIGIN}/r/{}", recovery["id"].as_str().unwrap())
    );
    let code = recovery["id"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 32, "192-bit base64url code");

    // GET renders the SPA shell: same body for a REAL code, a MALFORMED code and a
    // code that was never issued - nothing about the response depends on a lookup.
    let mut bodies = Vec::new();
    for path in [
        format!("/r/{code}"),
        "/r/not-a-code".to_string(),
        "/r/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA0".to_string(),
    ] {
        let shell = get_with(&app, &path, &[]).await;
        assert_eq!(shell.status(), StatusCode::OK, "{path}");
        assert!(
            shell.headers().get("set-cookie").is_none(),
            "GET never sets a cookie: {path}"
        );
        assert_eq!(shell.headers().get("cache-control").unwrap(), "no-store");
        assert!(shell.headers().get("content-security-policy").is_some());
        assert!(
            shell
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        bodies.push(bytes_of(shell).await);
    }
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(bodies[0], bodies[2]);
    assert_eq!(
        String::from_utf8_lossy(&bodies[0]),
        INDEX_HTML,
        "the SPA shell itself"
    );
    // HEAD and GET agree; other methods are refused without touching anything.
    assert_eq!(
        send(&app, "HEAD", &format!("/r/{code}"), None, &[])
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        send(
            &app,
            "POST",
            &format!("/r/{code}"),
            Some("{}".into()),
            &[("content-type", "application/json"), ("origin", ORIGIN)]
        )
        .await
        .status(),
        StatusCode::METHOD_NOT_ALLOWED
    );

    // "Never consumes": after many GETs the token is still unredeemed, the
    // revision is unchanged (no view_count bump, C9) and no audit row was written.
    let revision_before = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await)
        .await["revision"]
        .clone();
    for _ in 0..5 {
        assert_eq!(
            get_with(&app, &format!("/r/{code}"), &[]).await.status(),
            StatusCode::OK
        );
    }
    let revision_after = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await)
        .await["revision"]
        .clone();
    assert_eq!(revision_before, revision_after);
    let audit = json_of(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{tid}/audit"),
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    let actions: Vec<&str> = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions.iter().filter(|a| **a == "RECOVERY_ISSUED").count(),
        1
    );
    assert!(
        !actions.iter().any(|a| a.contains("REDEEM")),
        "GET never writes a redeem row: {actions:?}"
    );
    // And the pass still redeems (AC-R3 prefetch immunity).
    let redeemed = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(
        redeemed.status(),
        StatusCode::OK,
        "the code survived every GET"
    );
}

// ---------------------------------------------------------------------------
// AC-P4 - QR SVGs are generated locally from the detected / public URLs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn qr_svg_encodes_detected_and_public_urls() {
    // With PUBLIC_URL configured every QR points at the public origin.
    let app = build(Some("https://bracket.example")).await;
    let tid = create_event(&app, "QR Cup").await;
    let expected = |payload: String| hb_server::qr::svg_for_url(&payload).unwrap();
    for (uri, payload) in [
        (
            "/api/join-qr.svg".to_string(),
            "https://bracket.example/join".to_string(),
        ),
        (
            "/api/tv-qr.svg".to_string(),
            "https://bracket.example/tv".to_string(),
        ),
        (
            format!("/api/t/{tid}/join-qr.svg"),
            format!("https://bracket.example/t/{tid}/join"),
        ),
    ] {
        let response = get_with(&app, &uri, &[]).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("image/svg+xml")
        );
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        let svg = String::from_utf8(bytes_of(response).await).unwrap();
        assert_eq!(svg, expected(payload.clone()), "{uri} encodes {payload}");
        // Locally generated, monochrome, zero external references (B2 path grammar).
        assert!(svg.contains("<path d=\"M"));
        assert!(svg.contains("shape-rendering=\"crispEdges\""));
        // Zero external requests: the only URL is the XML namespace declaration.
        assert_eq!(svg.matches("http").count(), 1, "only xmlns: {svg}");
        assert!(svg.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(
            !svg.contains("href=")
                && !svg.contains("<script")
                && !svg.contains("<image")
                && !svg.contains("<foreignObject"),
            "no external resource in the SVG"
        );
        let path = svg
            .split("<path d=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        assert!(
            path.split('z')
                .filter(|s| !s.is_empty())
                .all(|s| s.starts_with('M') && s.contains(' ')),
            "B2: M<x> <y>"
        );
    }
    // ?base=lan selects the detected LAN origin for the counter QR.
    let lan = app.state.config.lan_or_base();
    let response = get_with(&app, "/api/join-qr.svg?base=lan", &[]).await;
    assert_eq!(
        String::from_utf8(bytes_of(response).await).unwrap(),
        expected(format!("{lan}/join"))
    );
    // Without PUBLIC_URL the QRs fall back to the detected LAN / loopback URL.
    let lan_app = build(None).await;
    let base = lan_app.state.config.qr_base_url();
    assert!(!base.starts_with("https://bracket.example"));
    let response = get_with(&lan_app, "/api/join-qr.svg", &[]).await;
    assert_eq!(
        String::from_utf8(bytes_of(response).await).unwrap(),
        expected(format!("{base}/join"))
    );
    // An unknown tournament is a JSON 404, never a QR.
    let missing = get_with(
        &app,
        "/api/t/01900000-0000-7000-8000-00000000beef/join-qr.svg",
        &[],
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// C14 - CLI flag > env var > default, for every knob
// ---------------------------------------------------------------------------

#[tokio::test]
async fn config_resolves_bind_db_web_dist_cli_then_env() {
    // --help prints usage and is not an error (B16).
    let cli = parse_cli(["--help".to_string()]).unwrap();
    assert!(cli.show_help);
    assert!(CliArgs::usage_text().contains("--addr"));
    assert_eq!(parse_cli(["--bogus".to_string()]).is_err(), true);
    assert_eq!(
        parse_cli(["--addr".to_string()]).is_err(),
        true,
        "--addr needs a value"
    );

    // Environment is process-global: this is the only test in this binary that
    // touches it, and every variable is set explicitly (no std::env::remove_var
    // needed, each case overwrites).
    unsafe {
        std::env::set_var("HB_BIND_ADDR", "127.0.0.1:9000");
        std::env::set_var("PORT", "8787");
        std::env::set_var("HB_DB_PATH", "./env/homebracket.db");
        std::env::set_var("HB_WEB_DIST", "./env-dist");
        std::env::set_var("PUBLIC_URL", "https://public.example");
        std::env::set_var("HB_PUBLIC_URL", "https://hb-public.example");
        std::env::set_var("HB_MAX_SSE", "99999");
    }
    // Env only: PORT overrides just the port of HB_BIND_ADDR (B17: docker -e PORT).
    let env_only = Config::load(CliArgs::default()).unwrap();
    assert_eq!(
        env_only.bind_addr,
        "127.0.0.1:8787".parse().unwrap(),
        "host kept, port from PORT"
    );
    assert_eq!(
        env_only.db_path,
        std::path::PathBuf::from("./env/homebracket.db")
    );
    assert_eq!(
        env_only.web_dist.as_deref(),
        Some(std::path::Path::new("./env-dist"))
    );
    assert_eq!(
        env_only.public_url.as_deref(),
        Some("https://hb-public.example"),
        "HB_PUBLIC_URL beats PUBLIC_URL"
    );
    assert_eq!(
        env_only.sse_global_max, 4096,
        "HB_MAX_SSE is clamped to 1..=4096"
    );
    unsafe {
        std::env::set_var("HB_MAX_SSE", "0");
    }
    assert_eq!(Config::load(CliArgs::default()).unwrap().sse_global_max, 1);
    unsafe {
        std::env::set_var("HB_MAX_SSE", "not-a-number");
    }
    assert!(Config::load(CliArgs::default()).is_err());
    unsafe {
        std::env::set_var("HB_MAX_SSE", "");
    }

    // CLI beats env for every knob, and --addr beats PORT outright.
    let cli = parse_cli([
        "--addr".to_string(),
        "0.0.0.0:7000".to_string(),
        "--db".to_string(),
        "./cli/hb.db".to_string(),
        "--web-dist".to_string(),
        "./cli-dist".to_string(),
        "--public-url".to_string(),
        "https://cli.example/".to_string(),
    ])
    .unwrap();
    let resolved = Config::load(cli).unwrap();
    assert_eq!(
        resolved.bind_addr,
        "0.0.0.0:7000".parse().unwrap(),
        "--addr wins over HB_BIND_ADDR and PORT"
    );
    assert_eq!(resolved.db_path, std::path::PathBuf::from("./cli/hb.db"));
    assert_eq!(
        resolved.web_dist.as_deref(),
        Some(std::path::Path::new("./cli-dist"))
    );
    assert_eq!(
        resolved.public_url.as_deref(),
        Some("https://cli.example"),
        "--public-url beats env; trailing slash removed (B16)"
    );

    // Defaults when nothing is set anywhere.
    unsafe {
        std::env::set_var("HB_BIND_ADDR", "");
        std::env::set_var("PORT", "");
        std::env::set_var("HB_DB_PATH", "");
        std::env::set_var("HB_WEB_DIST", "");
        std::env::set_var("PUBLIC_URL", "");
        std::env::set_var("HB_PUBLIC_URL", "");
        std::env::set_var("HB_DATA_DIR", "");
    }
    let defaults = Config::load(CliArgs::default()).unwrap();
    assert_eq!(
        defaults.bind_addr,
        "0.0.0.0:8080".parse().unwrap(),
        "C14 default bind"
    );
    assert_eq!(
        defaults.db_path,
        std::path::PathBuf::from("./data/homebracket.db"),
        "B16 default db path"
    );
    assert!(defaults.public_url.is_none());
    assert_eq!(defaults.sse_global_max, 256);
    // HB_DATA_DIR alone selects <dir>/homebracket.db.
    unsafe {
        std::env::set_var("HB_DATA_DIR", "/data");
    }
    assert_eq!(
        Config::load(CliArgs::default()).unwrap().db_path,
        std::path::PathBuf::from("/data").join("homebracket.db")
    );
    unsafe {
        std::env::set_var("HB_DATA_DIR", "");
    }
    // A database inside the static web root is refused (it would be downloadable).
    let inside = parse_cli([
        "--db".to_string(),
        "./dist/hb.db".to_string(),
        "--web-dist".to_string(),
        "./dist".to_string(),
    ])
    .unwrap();
    let err = Config::load(inside).unwrap_err();
    assert!(err.contains("static web root"), "{err}");
    let inside_env = parse_cli([
        "--db".to_string(),
        "./dist/sub/hb.db".to_string(),
        "--web-dist".to_string(),
        "./dist".to_string(),
    ])
    .unwrap();
    assert!(Config::load(inside_env).is_err());
    // The default frontend is the embedded shell when this binary carries one, else
    // ./web/dist on disk for a dev build compiled without it (B17).
    let frontend = Config::load(CliArgs::default()).unwrap().web_dist;
    if hb_server::embedded::is_available() {
        assert_eq!(frontend, None, "the embedded web/dist is served by default");
        assert!(hb_server::embedded::get("index.html").is_some());
        assert!(!hb_server::embedded::INDEX_HTML.is_empty());
    } else if std::path::Path::new("./web/dist").is_dir() {
        assert_eq!(
            frontend.as_deref(),
            Some(std::path::Path::new("./web/dist"))
        );
    } else {
        assert_eq!(frontend, None);
    }
    // Invalid values fail startup instead of being ignored.
    unsafe {
        std::env::set_var("HB_BIND_ADDR", "not-an-address");
    }
    assert!(Config::load(CliArgs::default()).is_err());
    unsafe {
        std::env::set_var("HB_BIND_ADDR", "");
    }
    unsafe {
        std::env::set_var("HB_COOKIE_SECURE", "maybe");
    }
    assert!(Config::load(CliArgs::default()).is_err());
    unsafe {
        std::env::set_var("HB_COOKIE_SECURE", "");
    }
    unsafe {
        std::env::set_var("HB_ADMIN_PASSCODE", "short");
    }
    assert!(
        Config::load(CliArgs::default()).is_err(),
        "8..=128 printable enforced at startup (C14)"
    );
    unsafe {
        std::env::set_var("HB_ADMIN_PASSCODE", "eight-88");
    }
    assert_eq!(
        Config::load(CliArgs::default())
            .unwrap()
            .admin_passcode
            .as_deref(),
        Some("eight-88")
    );
    unsafe {
        std::env::set_var("HB_ADMIN_PASSCODE", "");
    }
}
