//! Privacy & GDPR lifecycle tests (PG gates): exact Set-Cookie flags, zero
//! secret hashes in any JSON / SSE / export surface, purged credential tables
//! after conclusion (verified against the SQLite file itself), locally
//! generated QR SVGs with zero external URLs, and zero identity echo.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use hb_server::AppState;
use hb_server::config::Config;
use hb_store::Store;
use serde_json::{Value, json};
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Harness (file-backed store: the PG credential-purge proof reads the SQLite
// file directly, so this suite does not use the in-memory store)
// ---------------------------------------------------------------------------

struct TestApp {
    router: Router,
    /// The shared state (pg05 reads store seams / clock config directly).
    _state: Arc<AppState>,
    _dir: tempfile::TempDir,
}

/// The deployment origin of this harness (PUBLIC_URL of the test config).
const ORIGIN: &str = "http://homebracket.test";

fn base_config(db_path: std::path::PathBuf, dist: std::path::PathBuf) -> Config {
    Config {
        bind_addr: "127.0.0.1:8125".parse().unwrap(),
        db_path,
        demo_mode: false,
        db_explicit: true,
        web_dist: Some(dist),
        public_url: Some("http://homebracket.test".into()),
        admin_passcode: None,
        cookie_secure_override: None,
        trust_forwarded_proto: false,
        login_backoff_base_ms: 40,
        login_backoff_max_ms: 160,
        sse_ping_interval_ms: 80,
        sse_global_max: 256,
        sse_per_tournament_max: 128,
        sse_per_session_max: 2,
    }
}

async fn app() -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<!doctype html><html><body><div id=root></div></body></html>",
    )
    .unwrap();
    let store = Store::open(dir.path().join("homebracket.db")).unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let state = AppState::new(
        Arc::new(store),
        base_config(dir.path().join("unused.db"), dist),
    );
    let router = hb_server::build_router(Arc::clone(&state));
    TestApp {
        router,
        _state: state,
        _dir: dir,
    }
}

/// An app whose SQLite database lives at an explicit path (for the purge proof).
async fn app_with_db(db_path: std::path::PathBuf) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<html><body><div id=root></div></body></html>",
    )
    .unwrap();
    let store = Store::open(&db_path).unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let state = AppState::new(Arc::new(store), base_config(db_path, dist));
    let router = hb_server::build_router(Arc::clone(&state));
    TestApp {
        router,
        _state: state,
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
    let request = builder.body(Body::from(body.unwrap_or_default())).unwrap();
    app.router.clone().oneshot(request).await.unwrap()
}

async fn mutate(
    app: &TestApp,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Value,
) -> Response {
    let mut headers: Vec<(&str, &str)> = vec![
        ("content-type", "application/json"),
        ("origin", "http://homebracket.test"),
    ];
    if let Some(cookie) = cookie {
        headers.push(("cookie", cookie));
    }
    send(app, method, uri, Some(body.to_string()), &headers).await
}

async fn get_with(app: &TestApp, uri: &str, headers: &[(&str, &str)]) -> Response {
    send(app, "GET", uri, None, headers).await
}

/// Mutation against a specific app with ITS OWN origin (the CSRF guard is
/// origin-exact per deployment).
async fn mutate_own(
    app: &TestApp,
    origin: &'static str,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Value,
) -> Response {
    let mut headers: Vec<(&str, &str)> =
        vec![("content-type", "application/json"), ("origin", origin)];
    if let Some(cookie) = cookie {
        headers.push(("cookie", cookie));
    }
    send(app, method, uri, Some(body.to_string()), &headers).await
}

async fn bytes_of(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&bytes_of(response).await).expect("JSON body")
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

struct Player {
    cookie: String,
    pid: String,
}

async fn join_player(app: &TestApp, tid: &str, name: &str) -> Player {
    let response = mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": name }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let set_cookie = first_set_cookie(&response);
    let body = json_of(response).await;
    Player {
        cookie: cookie_pair(&set_cookie),
        pid: body["participant"]["id"].as_str().unwrap().to_string(),
    }
}

/// The canonical never-serialize list (hb-core dto tests + spec 05 section 7.5).
const FORBIDDEN_KEYS: &[&str] = &[
    "token_hash",
    "admin_passcode_hash",
    "passcode_hash",
    "recovery_hash",
    "code_hash",
    "name_key",
    "alias_key",
    "settings_json",
    "session_token",
    "raw_token",
    "passcode",
];

fn scan_forbidden(value: &Value, path: &str, hits: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, nested) in map {
                if FORBIDDEN_KEYS.contains(&key.as_str()) {
                    hits.push(format!("{path}.{key}"));
                }
                scan_forbidden(nested, &format!("{path}.{key}"), hits);
            }
        }
        Value::Array(items) => {
            for (index, nested) in items.iter().enumerate() {
                scan_forbidden(nested, &format!("{path}[{index}]"), hits);
            }
        }
        _ => {}
    }
}

async fn assert_json_clean(response: Response, label: &str) -> Value {
    let status = response.status();
    assert!(status.is_success(), "{label} returned {status}");
    let body = json_of(response).await;
    let mut hits = Vec::new();
    scan_forbidden(&body, label, &mut hits);
    assert!(hits.is_empty(), "{label} leaked secret keys: {hits:?}");
    body
}

// ---------------------------------------------------------------------------
// PG: cookie flags
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg01_participant_cookie_carries_exactly_the_locked_flags() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Cookie Flags" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let response = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Ada" }),
    )
    .await;
    let set_cookie = first_set_cookie(&response);

    assert!(
        set_cookie.starts_with(&format!("hb_p_{tid}=")),
        "cookie named per tournament"
    );
    assert!(set_cookie.contains("HttpOnly"), "HttpOnly");
    assert!(set_cookie.contains("SameSite=Lax"), "SameSite=Lax");
    assert!(set_cookie.contains("Path=/"), "Path=/");
    assert!(set_cookie.contains("Max-Age=43200"), "Max-Age 12 h");
    assert!(!set_cookie.contains("Domain"), "never a Domain attribute");
    assert!(
        !set_cookie.contains("Secure"),
        "no Secure over plain LAN HTTP"
    );

    // The organizer cookie obeys the same rules.
    let admin_login = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    let admin_cookie = first_set_cookie(&admin_login);
    assert!(admin_cookie.starts_with("hb_admin="));
    assert!(admin_cookie.contains("HttpOnly"));
    assert!(admin_cookie.contains("SameSite=Lax"));
    assert!(admin_cookie.contains("Path=/"));
    assert!(admin_cookie.contains("Max-Age=43200"));
    assert!(!admin_cookie.contains("Domain"));
    assert!(!admin_cookie.contains("Secure"));
}

#[tokio::test]
async fn pg02_secure_flag_appears_over_https_and_the_explicit_override() {
    // PUBLIC_URL on https => Secure, even though the bind is plain HTTP.
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), "<html></html>").unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let mut config = base_config(dir.path().join("hb.db"), dist.clone());
    config.public_url = Some("https://bracket.example.com".into());
    let state = AppState::new(Arc::new(store), config);
    let https_app = TestApp {
        router: hb_server::build_router(Arc::clone(&state)),
        _state: state,
        _dir: dir,
    };
    // Mutations must carry THIS deployment's origin (the CSRF guard is origin-
    // exact per app).
    const HTTPS_ORIGIN: &str = "https://bracket.example.com";
    let admin_response = mutate_own(
        &https_app,
        HTTPS_ORIGIN,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(admin_response.status(), StatusCode::OK);
    let admin = cookie_pair(&first_set_cookie(&admin_response));
    let tid = {
        let response = mutate_own(
            &https_app,
            HTTPS_ORIGIN,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "HTTPS Event" }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let response = mutate_own(
        &https_app,
        HTTPS_ORIGIN,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Ada" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let set_cookie = first_set_cookie(&response);
    assert!(
        set_cookie.contains("Secure"),
        "https PUBLIC_URL => Secure cookie"
    );
    assert!(!set_cookie.contains("Domain"));

    // HB_COOKIE_SECURE=true wins even with an http PUBLIC_URL.
    let dir2 = tempfile::tempdir().unwrap();
    let dist2 = dir2.path().join("dist");
    std::fs::create_dir_all(&dist2).unwrap();
    std::fs::write(dist2.join("index.html"), "<html></html>").unwrap();
    let store2 = Store::open_in_memory().unwrap();
    store2.set_admin_passcode("organizer-passcode-1").unwrap();
    let mut config2 = base_config(dir2.path().join("hb.db"), dist2);
    config2.cookie_secure_override = Some(true);
    let state2 = AppState::new(Arc::new(store2), config2);
    let forced_app = TestApp {
        router: hb_server::build_router(Arc::clone(&state2)),
        _state: state2,
        _dir: dir2,
    };
    let admin_response2 = mutate_own(
        &forced_app,
        "http://homebracket.test",
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(admin_response2.status(), StatusCode::OK);
    let admin2 = cookie_pair(&first_set_cookie(&admin_response2));
    let tid2 = {
        let response = mutate_own(
            &forced_app,
            "http://homebracket.test",
            "POST",
            "/api/admin/tournaments",
            Some(&admin2),
            json!({ "name": "Forced Secure" }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let response = mutate_own(
        &forced_app,
        "http://homebracket.test",
        "POST",
        &format!("/api/t/{tid2}/join"),
        None,
        json!({ "display_name": "Bo" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert!(
        first_set_cookie(&response).contains("Secure"),
        "HB_COOKIE_SECURE=true forces Secure"
    );
}

// ---------------------------------------------------------------------------
// PG: zero secret hashes in every JSON surface
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg03_no_secret_hashes_on_any_json_surface() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Clean Surfaces", "format": "SWISS_TOP_CUT", "round_count": 2 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let players: Vec<Player> = [
        join_player(&app, &tid, "Ada").await,
        join_player(&app, &tid, "Bo").await,
    ]
    .into();
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    let mid = snapshot["snapshot"]["rounds"][0]["matches"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Drive the full surface set: public, participant, admin, exports, audit.
    assert_json_clean(get_with(&app, "/api/health", &[]).await, "health").await;
    assert_json_clean(get_with(&app, "/api/config", &[]).await, "config").await;
    assert_json_clean(get_with(&app, "/api/joinable", &[]).await, "joinable").await;
    assert_json_clean(
        get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await,
        "public snapshot",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            &format!("/api/t/{tid}/snapshot"),
            &[("cookie", players[0].cookie.as_str())],
        )
        .await,
        "participant snapshot",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            &format!("/api/t/{tid}/session"),
            &[("cookie", players[0].cookie.as_str())],
        )
        .await,
        "session view",
    )
    .await;
    assert_json_clean(get_with(&app, "/api/tv/snapshot", &[]).await, "tv snapshot").await;
    assert_json_clean(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{tid}"),
            &[("cookie", admin.as_str())],
        )
        .await,
        "admin envelope",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            "/api/admin/tournaments",
            &[("cookie", admin.as_str())],
        )
        .await,
        "admin list",
    )
    .await;
    assert_json_clean(
        get_with(&app, "/api/admin/settings", &[("cookie", admin.as_str())]).await,
        "settings",
    )
    .await;
    assert_json_clean(
        get_with(&app, "/api/admin/presets", &[("cookie", admin.as_str())]).await,
        "presets",
    )
    .await;
    assert_json_clean(
        get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await,
        "regulars",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{tid}/audit"),
            &[("cookie", admin.as_str())],
        )
        .await,
        "audit",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{tid}/export?format=json"),
            &[("cookie", admin.as_str())],
        )
        .await,
        "tournament export",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            "/api/admin/regulars/export?format=json",
            &[("cookie", admin.as_str())],
        )
        .await,
        "regulars export",
    )
    .await;
    assert_json_clean(
        get_with(
            &app,
            &format!(
                "/api/admin/tournaments/{tid}/participants/{}/export",
                players[0].pid
            ),
            &[("cookie", admin.as_str())],
        )
        .await,
        "participant export",
    )
    .await;
    assert_json_clean(
        mutate(
            &app,
            "POST",
            &format!("/api/t/{tid}/matches/{mid}/report"),
            Some(&players[0].cookie),
            json!({ "outcome": "WIN" }),
        )
        .await,
        "report response",
    )
    .await;

    // A wrong passcode never echoes anything beyond the canonical envelope.
    let wrong = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "wrong-wrong" }),
    )
    .await;
    let body = json_of(wrong).await;
    let mut hits = Vec::new();
    scan_forbidden(&body, "admin login failure", &mut hits);
    assert!(hits.is_empty());

    // The recovery view carries the URL + inline SVG but never a hash.
    let issued = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/recovery",
            players[1].pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let recovery = assert_json_clean(issued, "recovery view").await["recovery"].clone();
    assert!(recovery["svg"].is_string());
    assert!(recovery["url"].is_string());
}

// ---------------------------------------------------------------------------
// PG: SSE frames carry no secrets
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg04_sse_snapshot_frames_carry_no_secrets() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "SSE Privacy" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let ada = join_player(&app, &tid, "Ada").await;
    let _bo = join_player(&app, &tid, "Bo").await;

    let sse = get_with(
        &app,
        &format!("/api/t/{tid}/events"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    let mut stream = sse.into_body().into_data_stream();
    let mut buffer = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(1500);
    while buffer.matches("\n\n").count() < 1 {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(Ok(frame))) => buffer.push_str(&String::from_utf8_lossy(&frame)),
            _ => break,
        }
    }
    assert!(
        buffer.contains("event: snapshot"),
        "initial snapshot frame: {buffer}"
    );
    // The whole SSE payload is scanned: no secret keys anywhere.
    let data_start = buffer.find("data: ").unwrap();
    let data: String = buffer[data_start..]
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect();
    let parsed: Value = serde_json::from_str(&data).expect("snapshot data is JSON");
    let mut hits = Vec::new();
    scan_forbidden(&parsed, "sse snapshot", &mut hits);
    assert!(hits.is_empty(), "SSE frame leaked: {hits:?}");
    assert_eq!(
        parsed["me"]["participant"]["id"], ada.pid,
        "the cookie holder sees herself"
    );
}

// ---------------------------------------------------------------------------
// PG: credentials are purged from the database on conclusion (PG20)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg05_post_conclude_credential_tables_are_empty_on_disk() {
    let db_path = std::env::temp_dir().join(format!(
        "hb-privacy-purge-{}.db",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let app = app_with_db(db_path.clone()).await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Purge Proof", "format": "SWISS_TOP_CUT", "round_count": 2 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let ada = join_player(&app, &tid, "Ada").await;
    let _bo = join_player(&app, &tid, "Bo").await;

    // An unused recovery token exists before the conclusion.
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

    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let concluded = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/conclude"),
        Some(&admin),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(concluded.status(), StatusCode::OK);

    // Read the SQLite file directly: both credential tables are empty.
    let connection =
        rusqlite::Connection::open_with_flags(&db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let sessions: i64 = connection
        .query_row("SELECT COUNT(*) FROM participant_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    let recovery: i64 = connection
        .query_row("SELECT COUNT(*) FROM recovery_tokens", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sessions, 0, "participant_sessions purged on conclusion");
    assert_eq!(recovery, 0, "recovery_tokens purged on conclusion");
    let _ = connection;
    let _ = std::fs::remove_file(&db_path);
}

// ---------------------------------------------------------------------------
// PG: local QR SVGs contain zero external URLs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg06_local_qr_svgs_reference_zero_external_resources() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "QR Privacy" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for uri in [
        "/api/join-qr.svg",
        "/api/tv-qr.svg",
        &format!("/api/t/{tid}/join-qr.svg"),
    ] {
        let response = get_with(&app, uri, &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = String::from_utf8_lossy(&bytes_of(response).await).to_string();
        // The only http occurrence allowed is the SVG XML namespace.
        assert_eq!(
            body.matches("http").count(),
            1,
            "{uri} embeds an external URL"
        );
        assert!(body.contains("http://www.w3.org/2000/svg"));
        assert!(!body.contains("<script"), "{uri} embeds a script");
        assert!(!body.contains("<image"), "{uri} embeds an image reference");
        assert!(!body.contains("src="), "{uri} embeds a resource reference");
        assert!(!body.contains("href="), "{uri} embeds a link reference");
        assert!(body.contains("#14121d") && body.contains("#fffaf0"));
    }
}

// ---------------------------------------------------------------------------
// PG: recovery URLs are same-origin; the shell never sets cookies
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg07_recovery_urls_are_same_origin_and_the_shell_sets_nothing() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Same Origin" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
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
    let recovery = json_of(issued).await["recovery"].clone();
    let url = recovery["url"].as_str().unwrap();
    assert!(
        url.starts_with("http://homebracket.test/r/"),
        "same-origin recovery URL: {url}"
    );
    assert!(
        !url.contains("http://homebracket.test/r/http"),
        "no nested absolute URLs"
    );

    // The SPA shell and /r/:code answer with no cookie and no-store.
    for uri in [
        "/",
        "/admin",
        &format!("/r/{}", url.rsplit('/').next().unwrap()),
    ] {
        let response = get_with(&app, uri, &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers().get("set-cookie").is_none(),
            "{uri} sets a cookie"
        );
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    }
}

// ---------------------------------------------------------------------------
// PG: the server never echoes identity data (IP / User-Agent)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pg08_no_ip_or_user_agent_echo_in_any_response() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "No Echo" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let marker_ip = "203.0.113.7";
    let marker_agent = "FingerprintyMcAgent/9.9 (identity probe)";
    let headers = [
        ("x-forwarded-for", marker_ip),
        ("user-agent", marker_agent),
        ("cookie", ""),
    ];
    // Exercise public + admin surfaces WITH identity headers attached.
    let bodies = vec![
        bytes_of(get_with(&app, "/api/health", &headers).await).await,
        bytes_of(get_with(&app, "/api/config", &headers).await).await,
        bytes_of(get_with(&app, "/api/joinable", &headers).await).await,
        bytes_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &headers).await).await,
        bytes_of(
            get_with(
                &app,
                "/api/admin/tournaments",
                &[
                    ("cookie", admin.as_str()),
                    ("x-forwarded-for", marker_ip),
                    ("user-agent", marker_agent),
                ],
            )
            .await,
        )
        .await,
    ];
    for (index, body) in bodies.iter().enumerate() {
        let text = String::from_utf8_lossy(body);
        assert!(!text.contains(marker_ip), "surface {index} echoed the IP");
        assert!(
            !text.contains(marker_agent),
            "surface {index} echoed the User-Agent"
        );
    }
}

// ---------------------------------------------------------------------------
// PG1 / PG16 - no direct identifier is ever stored (zero accounts, zero
// fingerprinting): request headers never reach the database
// ---------------------------------------------------------------------------

#[tokio::test]
async fn privacy_no_direct_identifiers_stored() {
    let scratch = tempfile::tempdir().unwrap();
    let db_path = scratch.path().join("homebracket.db");
    let app = app_with_db(db_path.clone()).await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "No Identity Cup" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // Every request carries distinctive client identity a tracker would love.
    let agent = "Mozilla/5.0 (X11; Linux x86_64) IDENTMARKER-UA/7.0";
    let client_ip = "203.0.113.77";
    let headers = [
        ("content-type", "application/json"),
        ("origin", ORIGIN),
        ("user-agent", agent),
        ("x-forwarded-for", client_ip),
        ("x-real-ip", "198.51.100.9"),
        ("forwarded", "for=192.0.2.5;proto=http"),
        ("accept-language", "en-US,en;q=0.9"),
    ];
    let join = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Anon Player" }).to_string()),
        &headers,
    )
    .await;
    assert_eq!(join.status(), StatusCode::CREATED);
    let cookie = cookie_pair(&first_set_cookie(&join));
    let snapshot = send(
        &app,
        "GET",
        &format!("/api/t/{tid}/snapshot"),
        None,
        &[("user-agent", agent), ("x-forwarded-for", client_ip)],
    )
    .await;
    assert_eq!(snapshot.status(), StatusCode::OK);
    // An email address cannot even become a display name (the markup guard bans @).
    let email = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "ada@example.com" }).to_string()),
        &headers,
    )
    .await;
    assert_eq!(email.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let session = send(
        &app,
        "GET",
        &format!("/api/t/{tid}/session"),
        None,
        &[
            ("cookie", cookie.as_str()),
            ("user-agent", agent),
            ("x-forwarded-for", client_ip),
        ],
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    // None of it echoes back in any response.
    for response in [snapshot, session] {
        let body = String::from_utf8_lossy(&bytes_of(response).await).to_string();
        assert!(
            !body.contains("IDENTMARKER")
                && !body.contains(client_ip)
                && !body.contains("192.0.2.5"),
            "identifier echoed: {body}"
        );
    }
    // ...and none of it is stored: every TEXT value of every table is scanned.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(tables.len() >= 15);
    let mut scanned_values = 0usize;
    let mut everything = String::new();
    for table in &tables {
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let count = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..count {
                if let Ok(text) = row.get::<_, String>(i) {
                    scanned_values += 1;
                    everything.push_str(&text);
                    everything.push('\n');
                }
            }
        }
    }
    assert!(
        scanned_values > 20,
        "the database was really scanned ({scanned_values} values)"
    );
    for marker in [
        "IDENTMARKER",
        "203.0.113.77",
        "198.51.100.9",
        "192.0.2.5",
        "Mozilla",
        "accept-language",
        "en-US",
        "Forwarded",
    ] {
        assert!(
            !everything.contains(marker),
            "a client identifier reached the database: {marker}"
        );
    }
    // No column anywhere is an identity column (PG1: the schema is the store's
    // reviewed allow-list; this is the transport-side guard against drift).
    for table in &tables {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        let columns: Vec<String> = stmt
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for column in columns {
            let tokens: Vec<String> = column
                .to_lowercase()
                .split('_')
                .map(str::to_string)
                .collect();
            for banned in [
                "ip",
                "useragent",
                "agent",
                "device",
                "fingerprint",
                "email",
                "phone",
                "cookie",
                "ua",
            ] {
                assert!(
                    !tokens.contains(&banned.to_string()),
                    "PG1: {table}.{column} is an identity column"
                );
            }
        }
    }
}
