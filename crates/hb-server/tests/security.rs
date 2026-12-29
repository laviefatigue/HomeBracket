//! Security integration tests: the T1-T16 invariants of the unified test
//! registry exercised over the router - unauthenticated refusals, cross-match
//! and cross-tournament isolation, duplicate submissions, disputed matches
//! with the organizer override, recovery single-use/expiry/replay, admin
//! lockout backoff, cookie isolation, CSRF origin guard, the 16 KB body cap,
//! static traversal, security headers, SSE caps and post-conclude staleness.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use hb_server::AppState;
use hb_server::config::Config;
use hb_store::Store;
use serde_json::{Value, json};
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct TestApp {
    router: Router,
    state: Arc<AppState>,
    _dir: tempfile::TempDir,
}

/// Same as [app], callable from a test that already bound a local named `app`.
async fn new_app() -> TestApp {
    app().await
}

fn base_config(db_path: std::path::PathBuf, dist: std::path::PathBuf) -> Config {
    Config {
        bind_addr: "127.0.0.1:8124".parse().unwrap(),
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
    std::fs::write(dir.path().join("secret.txt"), "top secret payload").unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let state = AppState::new(Arc::new(store), base_config(dir.path().join("hb.db"), dist));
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

async fn started_two_player_event(app: &TestApp) -> (String, String, Vec<Player>) {
    let admin = login_admin(app).await;
    let tid = {
        let response = mutate(
            app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Security Cup", "format": "SWISS_TOP_CUT", "round_count": 2 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let players: Vec<Player> = [
        join_player(app, &tid, "Ada").await,
        join_player(app, &tid, "Bo").await,
    ]
    .into();
    let started = mutate(
        app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    (admin, tid, players)
}

async fn active_match_id(app: &TestApp, tid: &str) -> String {
    let snapshot = json_of(get_with(app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    snapshot["snapshot"]["rounds"][0]["matches"][0]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------
// T1 - unauthenticated requests are refused
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_unauthenticated_and_forged_player_result_rejected() {
    let app = app().await;
    let (_admin, tid, players) = started_two_player_event(&app).await;
    let mid = active_match_id(&app, &tid).await;

    // Participant endpoints without a cookie: 401 UNAUTHORIZED.
    let session = get_with(&app, &format!("/api/t/{tid}/session"), &[]).await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(session).await["error"]["code"], "UNAUTHORIZED");
    let report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        None,
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(report.status(), StatusCode::UNAUTHORIZED);

    // Admin endpoints without the organizer cookie: 401 ADMIN_UNAUTHORIZED.
    let list = get_with(&app, "/api/admin/tournaments", &[]).await;
    assert_eq!(list.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(list).await["error"]["code"], "ADMIN_UNAUTHORIZED");
    let settings = get_with(&app, "/api/admin/settings", &[]).await;
    assert_eq!(settings.status(), StatusCode::UNAUTHORIZED);
    let audit = get_with(&app, &format!("/api/admin/tournaments/{tid}/audit"), &[]).await;
    assert_eq!(audit.status(), StatusCode::UNAUTHORIZED);

    // T1 / AC-A7: a forged player result - a never-issued 256-bit token, a truncated
    // token - is refused with 401 and records nothing.
    let forged = format!(
        "hb_p_{tid}={}",
        "Qm9ndXNUb2tlblRoaXNJc05vdFJlYWxVbmRlckFueURvZWI"
            .chars()
            .take(43)
            .collect::<String>()
    );
    let forged_session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", forged.as_str())],
    )
    .await;
    assert_eq!(forged_session.status(), StatusCode::UNAUTHORIZED);
    let forged_report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&forged.as_str()),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(forged_report.status(), StatusCode::UNAUTHORIZED);
    let truncated: String = players[0].cookie.chars().take(20).collect();
    let truncated_session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", truncated.as_str())],
    )
    .await;
    assert_eq!(truncated_session.status(), StatusCode::UNAUTHORIZED);
    // AC-R2: cookie deletion severs access - no cookie means no session.
    let no_cookie_report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/cancel-submit"),
        None,
        json!({}),
    )
    .await;
    assert_eq!(no_cookie_report.status(), StatusCode::UNAUTHORIZED);
    // Nothing was recorded: the match is still OPEN with zero submissions.
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    assert_eq!(
        snapshot["snapshot"]["rounds"][0]["matches"][0]["status"],
        "OPEN"
    );
    assert_eq!(
        snapshot["snapshot"]["rounds"][0]["matches"][0]["submission_count"],
        0
    );
}

// ---------------------------------------------------------------------------
// T2 - cross-tournament cookie isolation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t2_cross_match_and_cross_tournament_injection_rejected() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let _ = &admin;
    let tid1 = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Event One" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let tid2 = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Event Two" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let ada = join_player(&app, &tid1, "Ada").await;

    // Ada's event-one cookie says nothing about event two.
    let cross = get_with(
        &app,
        &format!("/api/t/{tid2}/session"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(cross.status(), StatusCode::UNAUTHORIZED);
    let cross_snapshot = get_with(
        &app,
        &format!("/api/t/{tid2}/snapshot"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(json_of(cross_snapshot).await["me"], Value::Null);
    // And no cookie at all is still a 401 on event one.
    let none = get_with(&app, &format!("/api/t/{tid1}/session"), &[]).await;
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);

    // AC-A3 / T2: a real token replayed under ANOTHER event's cookie name is a
    // cross-tournament injection attempt. It never opens event two (401), event
    // two's public view carries nothing of Ada, and the dead cookie is cleared (B8).
    let _bo = join_player(&app, &tid2, "Bo").await;
    let _cy = join_player(&app, &tid2, "Cy").await;
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid2}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let injected = format!("hb_p_{tid2}={}", ada.cookie.split('=').nth(1).unwrap());
    let injected_session = get_with(
        &app,
        &format!("/api/t/{tid2}/session"),
        &[("cookie", injected.as_str())],
    )
    .await;
    assert_eq!(injected_session.status(), StatusCode::UNAUTHORIZED);
    let cleared = injected_session
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    assert!(
        cleared.contains("Max-Age=0"),
        "a dead cross-event cookie is cleared: {cleared}"
    );
    let tid2_snapshot = json_of(
        get_with(
            &app,
            &format!("/api/t/{tid2}/snapshot"),
            &[("cookie", injected.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(tid2_snapshot["me"], Value::Null);
    let names: Vec<&str> = tid2_snapshot["snapshot"]["participants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["display_name"].as_str().unwrap())
        .collect();
    assert!(
        !names.contains(&"Ada"),
        "rosters never cross events: {names:?}"
    );
    // A t1 cookie injected into t2's report route is refused before any write.
    let mid2 = active_match_id(&app, &tid2).await;
    let cross_report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid2}/matches/{mid2}/report"),
        Some(&injected.as_str()),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(cross_report.status(), StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// T3 - cross-match report is refused (NOT_SEATED)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t03_reporting_a_match_you_are_not_seated_in_is_a_403() {
    let app = app().await;
    let (admin, _tid, _players) = started_two_player_event(&app).await;
    // A four-player field gives two opening matches.
    let tid4 = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Four Field", "format": "SWISS_TOP_CUT", "round_count": 2 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let players: Vec<Player> = [
        join_player(&app, &tid4, "Ada").await,
        join_player(&app, &tid4, "Bo").await,
        join_player(&app, &tid4, "Cy").await,
        join_player(&app, &tid4, "Dee").await,
    ]
    .into();
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid4}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid4}/snapshot"), &[]).await).await;
    let matches = snapshot["snapshot"]["rounds"][0]["matches"]
        .as_array()
        .unwrap()
        .to_vec();
    assert_eq!(matches.len(), 2);

    // Ada sits in match 0; a player from match 1 reports match 0.
    let match0_seats: Vec<String> = matches[0]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["participant_id"].as_str().unwrap().to_string())
        .collect();
    let outsider = players
        .iter()
        .find(|p| !match0_seats.contains(&p.pid))
        .expect("a player seated in the other match");
    let response = mutate(
        &app,
        "POST",
        &format!(
            "/api/t/{tid4}/matches/{}/report",
            matches[0]["id"].as_str().unwrap()
        ),
        Some(&outsider.cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_of(response).await["error"]["code"], "NOT_SEATED");
}

// ---------------------------------------------------------------------------
// T4 - duplicate submission is a 409
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t04_a_second_vote_by_the_same_participant_is_refused() {
    let app = app().await;
    let (_admin, tid, players) = started_two_player_event(&app).await;
    let mid = active_match_id(&app, &tid).await;

    let first = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(first.status(), StatusCode::OK);
    let duplicate = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(duplicate).await["error"]["code"],
        "DUPLICATE_SUBMISSION"
    );
}

// ---------------------------------------------------------------------------
// T5 - conflicting submissions go DISPUTED; only the organizer exits it
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t4_mismatch_enters_disputed_and_admin_override_audited() {
    let app = app().await;
    let (admin, tid, players) = started_two_player_event(&app).await;
    let mid = active_match_id(&app, &tid).await;

    for player in &players {
        let response = mutate(
            &app,
            "POST",
            &format!("/api/t/{tid}/matches/{mid}/report"),
            Some(&player.cookie),
            json!({ "outcome": "WIN" }),
        )
        .await;
        let body = json_of(response).await;
        assert!(
            body["match"]["status"] == "PENDING_CONFIRM" || body["match"]["status"] == "DISPUTED"
        );
    }
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    assert_eq!(
        snapshot["snapshot"]["rounds"][0]["matches"][0]["status"],
        "DISPUTED"
    );

    // Participants cannot leave DISPUTED by reporting again.
    let third_vote = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(third_vote.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(third_vote).await["error"]["code"],
        "MATCH_NOT_REPORTABLE"
    );

    // The organizer's override is the only exit.
    let resolved = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/matches/{mid}/resolve"),
        Some(&admin),
        json!({ "winner_id": players[1].pid, "reason": "organizer ruling" }),
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let resolved = json_of(resolved).await;
    assert_eq!(resolved["match"]["resolved_by"], "ADMIN_OVERRIDE");
    assert_eq!(resolved["match"]["winner_id"], players[1].pid);

    // AC-A5 / T4: the override is the ONE audited step. Participant reports and
    // the dispute itself write no audit row (C3 note 6); the organizer's ruling
    // is recorded with its reason.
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
        actions.iter().filter(|a| **a == "MATCH_OVERRIDE").count(),
        1,
        "{actions:?}"
    );
    assert!(
        !actions
            .iter()
            .any(|a| a.contains("SUBMIT") || a.contains("DUAL")),
        "no audit row for participant votes: {actions:?}"
    );
    let row = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "MATCH_OVERRIDE")
        .unwrap();
    assert_eq!(row["reason"], "organizer ruling");
    assert_eq!(row["actor_type"], "ORGANIZER");
    assert_eq!(row["detail"]["previous_status"], "DISPUTED");
    // Resolved matches are terminal: cancel-submit is refused (B5 order: seated first).
    let cancel = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/cancel-submit"),
        Some(&players[0].cookie),
        json!({}),
    )
    .await;
    assert_eq!(cancel.status(), StatusCode::CONFLICT);
}

// ---------------------------------------------------------------------------
// T6 - GET /r/:code never consumes; redeem is single-use and kills old sessions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t5_recovery_get_non_consuming_atomic_single_use() {
    let app = app().await;
    let (admin, tid, players) = started_two_player_event(&app).await;

    let issued = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/recovery",
            players[0].pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let recovery = json_of(issued).await["recovery"].clone();
    let code = recovery["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    // GET /r/:code serves the SPA shell, sets NO cookie and consumes NOTHING.
    let shell = get_with(&app, &format!("/r/{code}"), &[]).await;
    assert_eq!(shell.status(), StatusCode::OK);
    assert!(shell.headers().get("set-cookie").is_none());
    assert_eq!(shell.headers().get("cache-control").unwrap(), "no-store");
    assert!(String::from_utf8_lossy(&bytes_of(shell).await).contains("id=root"));

    // The pass is still redeemable after any number of passive GETs.
    for _ in 0..3 {
        let shell = get_with(&app, &format!("/r/{code}"), &[]).await;
        assert_eq!(shell.status(), StatusCode::OK);
    }
    let redeemed = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(redeemed.status(), StatusCode::OK);
    let fresh_cookie = cookie_pair(&first_set_cookie(&redeemed));
    let body = json_of(redeemed).await;
    assert_eq!(body["participant_id"], players[0].pid);

    // The old session is dead; the rotated one works.
    let old = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(old.status(), StatusCode::UNAUTHORIZED);
    let new = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", fresh_cookie.as_str())],
    )
    .await;
    assert_eq!(new.status(), StatusCode::OK);

    // Replay: the same code answers the identical 410 body (anti-enumeration).
    let replay = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(replay.status(), StatusCode::GONE);
    let replay_body = bytes_of(replay).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&replay_body).unwrap()["error"]["code"],
        "RECOVERY_UNAVAILABLE"
    );
    let unknown = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": "AAAAaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::GONE);
    let unknown_body = bytes_of(unknown).await;
    assert_eq!(
        replay_body, unknown_body,
        "every refusal carries the byte-identical body"
    );

    // AC-R4 "atomic": two concurrent redeems of one fresh code yield exactly one
    // 200 and one 410 - the single-use UPDATE is the race guard.
    let second = mutate(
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
    let code2 = json_of(second).await["recovery"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    let (a, b) = tokio::join!(
        mutate(
            &app,
            "POST",
            "/api/recovery/redeem",
            None,
            json!({ "code": code2.clone() })
        ),
        mutate(
            &app,
            "POST",
            "/api/recovery/redeem",
            None,
            json!({ "code": code2 })
        ),
    );
    let statuses = [a.status(), b.status()];
    assert!(statuses.contains(&StatusCode::OK), "{statuses:?}");
    assert_eq!(
        statuses.iter().filter(|s| **s == StatusCode::OK).count(),
        1,
        "exactly one redeem succeeds: {statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|s| **s == StatusCode::GONE).count(),
        1
    );
}

// ---------------------------------------------------------------------------
// T7 - expired recovery codes answer 410 (store clock seam)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t07_expired_recovery_codes_answer_410() {
    let app = app().await;
    let (admin, tid, players) = started_two_player_event(&app).await;
    let issued = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/recovery",
            players[0].pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let recovery = json_of(issued).await["recovery"].clone();
    let code = recovery["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    // Wind the store clock past the 5-minute TTL.
    let now = app.state.store.now_ms();
    app.state
        .store
        .set_clock(Box::new(move || now + 6 * 60 * 1000));
    let expired = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(expired.status(), StatusCode::GONE);
    assert_eq!(
        json_of(expired).await["error"]["code"],
        "RECOVERY_UNAVAILABLE"
    );
}

// ---------------------------------------------------------------------------
// T12 - admin passcode failures lock login out with a doubling backoff
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t6_admin_passcode_constant_time_rate_limited() {
    // A dedicated app with a 3-second window: wide enough to be robust under
    // parallel test load, and the release wait stays bounded.
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), "<html><body>shell</body></html>").unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let mut config = base_config(dir.path().join("hb.db"), dist);
    config.login_backoff_base_ms = 3000;
    config.login_backoff_max_ms = 4000;
    let state = AppState::new(Arc::new(store), config);
    let app = TestApp {
        router: hb_server::build_router(Arc::clone(&state)),
        state,
        _dir: dir,
    };

    for _ in 0..5 {
        let wrong = mutate(
            &app,
            "POST",
            "/api/admin/session",
            None,
            json!({ "passcode": "not-the-passcode" }),
        )
        .await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(json_of(wrong).await["error"]["code"], "ADMIN_UNAUTHORIZED");
    }
    // The sixth attempt is locked out regardless of the passcode.
    let locked = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(locked.headers().get("retry-after").is_some());
    assert_eq!(json_of(locked).await["error"]["code"], "RATE_LIMITED");

    // After the backoff window the correct passcode works and the failure
    // counter resets.
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    let ok = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    // And a fresh failure streak starts from scratch (not already locked):
    // four more failures stay open, the fifth sets the lock, and the next
    // attempt is refused.
    for _ in 0..4 {
        let wrong = mutate(
            &app,
            "POST",
            "/api/admin/session",
            None,
            json!({ "passcode": "wrong" }),
        )
        .await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    }
    let fifth_failure = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "wrong" }),
    )
    .await;
    assert_eq!(fifth_failure.status(), StatusCode::UNAUTHORIZED);
    let locked_again = mutate(
        &app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    assert_eq!(locked_again.status(), StatusCode::TOO_MANY_REQUESTS);

    // T6 / B9: the passcode is 8..=128 printable characters (Argon2id at rest,
    // verified in constant time by hb-store). A too-short or too-long change is
    // refused; a valid change kills every existing organizer cookie.
    let fresh = new_app().await;
    let admin = login_admin(&fresh).await;
    let too_short = mutate(
        &fresh,
        "POST",
        "/api/admin/passcode",
        Some(&admin),
        json!({ "new_passcode": "short" }),
    )
    .await;
    assert_eq!(too_short.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json_of(too_short).await["error"]["code"],
        "INVALID_PASSCODE"
    );
    let too_long = mutate(
        &fresh,
        "POST",
        "/api/admin/passcode",
        Some(&admin),
        json!({ "new_passcode": "x".repeat(129) }),
    )
    .await;
    assert_eq!(too_long.status(), StatusCode::UNAUTHORIZED);
    // The organizer cookie survived the refusals.
    assert_eq!(
        get_with(&fresh, "/api/admin/settings", &[("cookie", admin.as_str())])
            .await
            .status(),
        StatusCode::OK
    );
    let changed = mutate(
        &fresh,
        "POST",
        "/api/admin/passcode",
        Some(&admin),
        json!({ "new_passcode": "eight-88" }),
    )
    .await;
    assert_eq!(changed.status(), StatusCode::OK);
    assert_eq!(json_of(changed).await["changed"], true);
    let old_cookie_dead =
        get_with(&fresh, "/api/admin/settings", &[("cookie", admin.as_str())]).await;
    assert_eq!(
        old_cookie_dead.status(),
        StatusCode::UNAUTHORIZED,
        "B9: no organizer cookie survives a passcode change"
    );
    let new_login = mutate(
        &fresh,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "eight-88" }),
    )
    .await;
    assert_eq!(new_login.status(), StatusCode::OK);
    // Rotating on re-login (B9): the previous cookie is revoked when a fresh one is minted.
    let first_cookie = cookie_pair(&first_set_cookie(&new_login));
    let relogin = mutate(
        &fresh,
        "POST",
        "/api/admin/session",
        Some(&first_cookie),
        json!({ "passcode": "eight-88" }),
    )
    .await;
    assert_eq!(relogin.status(), StatusCode::OK);
    let second_cookie = cookie_pair(&first_set_cookie(&relogin));
    assert_ne!(first_cookie, second_cookie);
    assert_eq!(
        get_with(
            &fresh,
            "/api/admin/settings",
            &[("cookie", first_cookie.as_str())]
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED,
        "the old admin session was rotated away"
    );
    assert_eq!(
        get_with(
            &fresh,
            "/api/admin/settings",
            &[("cookie", second_cookie.as_str())]
        )
        .await
        .status(),
        StatusCode::OK
    );
}

// ---------------------------------------------------------------------------
// T10 - cookie isolation between the participant and organizer realms
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t10_participant_and_admin_cookies_are_mutually_foreign() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let (_admin2, tid, players) = started_two_player_event(&app).await;

    // A participant cookie never opens the organizer surface.
    let forbidden = get_with(
        &app,
        "/api/admin/tournaments",
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::UNAUTHORIZED);
    let forbidden = get_with(
        &app,
        "/api/admin/settings",
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(forbidden.status(), StatusCode::UNAUTHORIZED);

    // The organizer cookie never opens a participant pass (no hb_p_<tid>).
    let admin_session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", admin.as_str())],
    )
    .await;
    assert_eq!(admin_session.status(), StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// T13 - CSRF: cross-site origins are refused; wrong media type too
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t8_csrf_origin_and_content_type_enforced() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "CSRF Cup" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // A foreign Origin is refused with 403 ORIGIN_MISMATCH before any body
    // is read.
    let evil = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Evil Eve" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://evil.example"),
        ],
    )
    .await;
    assert_eq!(evil.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_of(evil).await["error"]["code"], "ORIGIN_MISMATCH");

    // A null Origin (sandboxed iframe) is equally foreign.
    let null_origin = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Null Ned" }).to_string()),
        &[("content-type", "application/json"), ("origin", "null")],
    )
    .await;
    assert_eq!(null_origin.status(), StatusCode::FORBIDDEN);

    // A form-encoded mutation (text/plain style) is refused with 415.
    let form = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some("display_name=Form+Fiona".to_string()),
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("origin", "http://homebracket.test"),
        ],
    )
    .await;
    assert_eq!(form.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        json_of(form).await["error"]["code"],
        "UNSUPPORTED_MEDIA_TYPE"
    );

    // The same-origin request with JSON sails through.
    let same = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Home Hank" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://homebracket.test"),
        ],
    )
    .await;
    assert_eq!(same.status(), StatusCode::CREATED);

    // GET endpoints are never CSRF-guarded (no Origin needed).
    let plain_get = get_with(&app, "/api/joinable", &[]).await;
    assert_eq!(plain_get.status(), StatusCode::OK);

    // B4 FAIL-CLOSED. Neither Origin nor Referer: 403 ORIGIN_MISMATCH.
    let anonymous = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "No Origin Nora" }).to_string()),
        &[("content-type", "application/json")],
    )
    .await;
    assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_of(anonymous).await["error"]["code"], "ORIGIN_MISMATCH");

    // A malformed Origin (no "://") is refused even with a valid Referer beside it.
    let malformed = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Malformed Mallory" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "evil.example"),
            ("referer", "http://homebracket.test/join"),
        ],
    )
    .await;
    assert_eq!(
        malformed.status(),
        StatusCode::FORBIDDEN,
        "Origin: evil.example must be refused"
    );
    assert_eq!(json_of(malformed).await["error"]["code"], "ORIGIN_MISMATCH");
    let schemeless_ref = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Schemeless Sam" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("referer", "homebracket.test/join"),
        ],
    )
    .await;
    assert_eq!(schemeless_ref.status(), StatusCode::FORBIDDEN);

    // A pathless Referer keeps working: its ?query and #fragment are stripped
    // before the comparison.
    let via_referer = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Referer Rita" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("referer", "http://homebracket.test?x=1#frag"),
        ],
    )
    .await;
    assert_eq!(via_referer.status(), StatusCode::CREATED);

    // A LAN deployment without PUBLIC_URL trusts its own Host header origin.
    let lan = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Lan Liam" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("host", "shop.lan:8080"),
            ("origin", "http://shop.lan:8080"),
        ],
    )
    .await;
    assert_eq!(lan.status(), StatusCode::CREATED);

    // PUT is a state-changing method too: guarded before it can reach a route.
    let put = send(
        &app,
        "PUT",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Put Pete" }).to_string()),
        &[("content-type", "application/json")],
    )
    .await;
    assert_eq!(put.status(), StatusCode::FORBIDDEN);
    // None of the refused attempts created a participant.
    let snapshot = json_of(get_with(&app, &format!("/api/t/{tid}/snapshot"), &[]).await).await;
    let names: Vec<&str> = snapshot["snapshot"]["participants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["display_name"].as_str().unwrap())
        .collect();
    assert!(
        !names.iter().any(|n| n.starts_with("No Origin")
            || n.starts_with("Malformed")
            || n.starts_with("Schemeless")
            || n.starts_with("Put")),
        "{names:?}"
    );
}

// ---------------------------------------------------------------------------
// T14 - the 16 KB body cap answers 413
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t14_oversized_bodies_answer_413() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Big Body" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let huge_name = "A".repeat(20 * 1024);
    let response = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": huge_name }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        json_of(response).await["error"]["code"],
        "PAYLOAD_TOO_LARGE"
    );

    // Unknown fields are refused with 400 (deny_unknown_fields contract).
    let unknown = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Ok", "extra": 1 }),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);
    // Malformed JSON too.
    let malformed = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some("{not json".to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://homebracket.test"),
        ],
    )
    .await;
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
}

// ---------------------------------------------------------------------------
// T15 - static traversal is rejected; unknown /api paths stay JSON 404
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t12_no_shell_exec_and_static_path_traversal_denied() {
    let app = app().await;
    // The secret file sits next to the web root (the tempdir itself).
    for uri in [
        "/../secret.txt",
        "/../../Cargo.toml",
        "/assets/../secret.txt",
        "/%2e%2e/secret.txt",
        "/assets/%2e%2e/%2e%2e/secret.txt",
        "/..%5csecret.txt",
    ] {
        let response = get_with(&app, uri, &[]).await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "GET {uri} must 404"
        );
        let body = bytes_of(response).await;
        let body = String::from_utf8_lossy(&body).to_string();
        assert!(
            !body.contains("top secret payload"),
            "{uri} leaked the secret"
        );
        assert!(
            !body.contains("id=root"),
            "{uri} fell back to the SPA shell"
        );
    }

    // Unknown /api paths: JSON 404, never the HTML shell.
    let unknown = get_with(&app, "/api/no/such/endpoint", &[]).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(
        unknown
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    assert_eq!(json_of(unknown).await["error"]["code"], "NOT_FOUND");

    // A malformed tournament id is a JSON TOURNAMENT_NOT_FOUND, not a shell.
    let bad = get_with(&app, "/api/t/not-a-uuid/snapshot", &[]).await;
    assert_eq!(bad.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(bad).await["error"]["code"], "TOURNAMENT_NOT_FOUND");

    // T12: the server never spawns a process - no shell, no child, at runtime.
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut scanned = 0;
    for entry in std::fs::read_dir(&src).unwrap().flatten() {
        let text = std::fs::read_to_string(entry.path()).unwrap();
        scanned += 1;
        for banned in [
            "std::process::Command",
            "process::Command",
            "Command::new",
            "tokio::process",
        ] {
            assert!(
                !text.contains(banned),
                "{} spawns a process: {banned}",
                entry.path().display()
            );
        }
    }
    assert!(
        scanned >= 5,
        "every server source file was scanned ({scanned})"
    );
    // The web shell itself is served without a directory listing.
    let listing = get_with(&app, "/assets/", &[]).await;
    assert_ne!(listing.status(), StatusCode::OK);
}

// ---------------------------------------------------------------------------
// T7 (headers) - the strict security header set rides on every response
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t7_xss_payloads_rejected_and_strict_csp_headers() {
    let app = app().await;
    // B16 (spec 06 section 3.3): object-src 'none', base-uri 'none'.
    let csp = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
    for uri in ["/", "/api/health", "/api/joinable"] {
        let response = get_with(&app, uri, &[]).await;
        let headers = response.headers();
        assert_eq!(
            headers.get("content-security-policy").unwrap(),
            csp,
            "CSP on {uri}"
        );
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
        assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    }
    // no-store on every /api response.
    let api = get_with(&app, "/api/health", &[]).await;
    assert_eq!(api.headers().get("cache-control").unwrap(), "no-store");
    // And on the recovery shell route.
    let shell = get_with(&app, "/r/whatevercode000000000000000000xx", &[]).await;
    assert_eq!(shell.headers().get("cache-control").unwrap(), "no-store");

    // T7 markup rules: no script unsafe-eval / unsafe-inline; the single tolerated
    // exception is style-src 'self' 'unsafe-inline'; object-src and base-uri are none.
    assert!(!csp.contains("unsafe-eval"), "{csp}");
    assert_eq!(csp.matches("unsafe-inline").count(), 1);
    assert!(csp.contains("style-src 'self' 'unsafe-inline';"), "{csp}");
    assert!(csp.contains("script-src 'self';"), "{csp}");
    assert!(csp.contains("object-src 'none';"), "{csp}");
    assert!(csp.contains("base-uri 'none';"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none';"), "{csp}");
    assert!(csp.contains("form-action 'self'"), "{csp}");

    // T7 XSS payloads are refused at validation (422) on every free-text input
    // (06 section 3.4: < > " \ / { } $ @ are rejected outright) and never echo
    // back raw.
    let admin = login_admin(&app).await;
    for payload in [
        "<script>alert(1)</script>",
        "\"><img src=x onerror=alert(1)>",
        "<b>Bold</b>",
    ] {
        let event = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": format!("x{payload}") }),
        )
        .await;
        assert_eq!(
            event.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "tournament name {payload:?}"
        );
        let body = bytes_of(event).await;
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "VALIDATION_FAILED");
        let body = String::from_utf8_lossy(&body).to_string();
        assert!(
            !body.contains("<script>") && !body.contains("<img"),
            "payload never echoes raw: {body}"
        );
    }
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "XSS Cup" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for payload in [
        "<b>Ada</b>",
        "a>bold",
        "say \"hi\"",
        "{template}",
        "$shell",
        "@handle",
        "back\\slash",
        "a/b",
    ] {
        let join = mutate(
            &app,
            "POST",
            &format!("/api/t/{tid}/join"),
            None,
            json!({ "display_name": payload }),
        )
        .await;
        assert_eq!(
            join.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "display name {payload:?}"
        );
        let body = String::from_utf8_lossy(&bytes_of(join).await).to_string();
        assert!(
            !body.contains("<b>") && !body.contains("<script>"),
            "payload never echoes raw: {body}"
        );
    }
    let created = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Safe & Sound!" }),
    )
    .await;
    assert_eq!(created.status(), StatusCode::CREATED);
}

// ---------------------------------------------------------------------------
// T16 - SSE connection caps answer 503 SSE_CAPACITY
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t11_sse_cap_and_join_rate_limit() {
    // A dedicated app with tiny caps.
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), "<html><body>shell</body></html>").unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let mut config = base_config(dir.path().join("hb.db"), dist);
    config.sse_per_tournament_max = 2;
    config.sse_global_max = 3;
    let state = AppState::new(Arc::new(store), config);
    let app = TestApp {
        router: hb_server::build_router(Arc::clone(&state)),
        state,
        _dir: dir,
    };

    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Crowded Stream" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let mut held = Vec::new();
    for i in 0..2 {
        let response = get_with(&app, &format!("/api/t/{tid}/events"), &[]).await;
        assert_eq!(response.status(), StatusCode::OK, "stream {i} connects");
        held.push(response);
    }
    // The third stream for the same tournament is over the per-event cap.
    let third = get_with(&app, &format!("/api/t/{tid}/events"), &[]).await;
    assert_eq!(third.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(third.headers().get("retry-after").is_some());
    assert_eq!(json_of(third).await["error"]["code"], "SSE_CAPACITY");

    // Another tournament still fits the global cap (slot 3 of 3).
    let tid2 = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Other Stream" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let other = get_with(&app, &format!("/api/t/{tid2}/events"), &[]).await;
    assert_eq!(other.status(), StatusCode::OK);
    held.push(other);
    // The global cap is now exhausted everywhere.
    let over = get_with(&app, "/api/tv/events", &[]).await;
    assert_eq!(over.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json_of(over).await["error"]["code"], "SSE_CAPACITY");

    // Dropping the streams frees the slots again.
    held.clear();
    let freed = get_with(&app, &format!("/api/t/{tid}/events"), &[]).await;
    assert_eq!(freed.status(), StatusCode::OK);

    // T11 / B16: identity-free join limits - burst 20 per tournament, 60 per minute
    // globally. Neither limiter is keyed by address or browser.
    let limited = new_app().await;
    let admin = login_admin(&limited).await;
    let mut events = Vec::new();
    for n in 0..3 {
        let response = mutate(
            &limited,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": format!("Flood {n}") }),
        )
        .await;
        events.push(
            json_of(response).await["tournament"]["id"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    // 20 joins on event 0 are fine; the 21st is RATE_LIMITED with Retry-After.
    for i in 0..20 {
        let ok = mutate(
            &limited,
            "POST",
            &format!("/api/t/{}/join", events[0]),
            None,
            json!({ "display_name": format!("P{i}") }),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::CREATED, "join {i}");
    }
    let burst = mutate(
        &limited,
        "POST",
        &format!("/api/t/{}/join", events[0]),
        None,
        json!({ "display_name": "One Too Many" }),
    )
    .await;
    assert_eq!(burst.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(burst.headers().get("retry-after").is_some());
    assert_eq!(json_of(burst).await["error"]["code"], "RATE_LIMITED");
    // 20 more on events 1 and 2 reach the global 60/min budget.
    for event in &events[1..3] {
        for i in 0..20 {
            let ok = mutate(
                &limited,
                "POST",
                &format!("/api/t/{event}/join"),
                None,
                json!({ "display_name": format!("Q{i}") }),
            )
            .await;
            assert_eq!(ok.status(), StatusCode::CREATED, "global budget join {i}");
        }
    }
    // The 61st join anywhere - here on a brand-new event whose own bucket is full -
    // is refused by the GLOBAL limiter.
    let fourth = mutate(
        &limited,
        "POST",
        "/api/admin/tournaments",
        Some(&admin),
        json!({ "name": "Fourth" }),
    )
    .await;
    let fourth = json_of(fourth).await["tournament"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let global = mutate(
        &limited,
        "POST",
        &format!("/api/t/{fourth}/join"),
        None,
        json!({ "display_name": "Over Budget" }),
    )
    .await;
    assert_eq!(
        global.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "the global 60/min join limit holds"
    );
    assert_eq!(json_of(global).await["error"]["code"], "RATE_LIMITED");
    // Reading stays unlimited and anonymous.
    assert_eq!(
        get_with(&limited, &format!("/api/t/{fourth}/snapshot"), &[])
            .await
            .status(),
        StatusCode::OK
    );
}

// ---------------------------------------------------------------------------
// T11 - post-conclude staleness: old sessions and codes are dead
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t11_post_conclude_sessions_and_recovery_are_dead() {
    let app = app().await;
    let (admin, tid, players) = started_two_player_event(&app).await;

    // An unused recovery token exists pre-conclude.
    let issued = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/recovery",
            players[0].pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let recovery = json_of(issued).await["recovery"].clone();
    let code = recovery["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    let concluded = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/conclude"),
        Some(&admin),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(concluded.status(), StatusCode::OK);
    let concluded = json_of(concluded).await;
    assert_eq!(concluded["credential_purged_at"].is_number(), true);

    // The participant cookie is stale: 401 everywhere.
    let stale = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);

    // The pass code is dead: 410.
    let dead_code = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(dead_code.status(), StatusCode::GONE);

    // Reporting with the stale cookie is refused.
    let mid = active_match_id(&app, &tid).await;
    let stale_report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(stale_report.status(), StatusCode::UNAUTHORIZED);

    // Joining a completed event is closed.
    let closed = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Late Larry" }),
    )
    .await;
    assert_eq!(closed.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(closed).await["error"]["code"], "JOIN_CLOSED");
}

// ---------------------------------------------------------------------------
// Extra harness: a file-backed app (audit rows and stored digests on disk)
// ---------------------------------------------------------------------------

async fn app_with_db(
    db_path: std::path::PathBuf,
) -> (tempfile::TempDir, std::path::PathBuf, TestApp) {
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
    let state = AppState::new(Arc::new(store), base_config(db_path.clone(), dist));
    let router = hb_server::build_router(Arc::clone(&state));
    (
        dir,
        db_path,
        TestApp {
            router,
            state,
            _dir: tempfile::tempdir().unwrap(),
        },
    )
}

fn raw(db: &std::path::Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(db).expect("raw connection");
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .unwrap();
    conn
}

async fn issue_recovery(app: &TestApp, admin: &str, tid: &str, pid: &str) -> String {
    let issued = mutate(
        app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/participants/{pid}/recovery"),
        Some(admin),
        json!({}),
    )
    .await;
    assert_eq!(issued.status(), StatusCode::OK);
    json_of(issued).await["recovery"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string()
}

/// Read SSE frames for up to `window`, returning every complete frame.
async fn drain_frames(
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

// ---------------------------------------------------------------------------
// T9 - cookie flags are exact; session fixation is defended
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t9_cookie_flags_https_and_fixation_defended() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Flag Cup" }),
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
        json!({ "display_name": "Flag Fiona" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let set_cookie = first_set_cookie(&response);
    // Exactly the locked flags over plain LAN HTTP: no Secure, never a Domain.
    assert!(
        set_cookie.starts_with(&format!("hb_p_{tid}=")),
        "{set_cookie}"
    );
    assert!(
        set_cookie.contains("; HttpOnly; SameSite=Lax; Path=/; Max-Age=43200"),
        "{set_cookie}"
    );
    assert!(
        !set_cookie.contains("Secure"),
        "LAN HTTP must not receive Secure: {set_cookie}"
    );
    assert!(
        !set_cookie.contains("Domain="),
        "host-only cookie: {set_cookie}"
    );
    let token = set_cookie
        .split(';')
        .next()
        .unwrap()
        .split('=')
        .nth(1)
        .unwrap();
    assert_eq!(token.len(), 43, "256-bit base64url token");
    assert!(
        token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    // The organizer cookie carries the same flags.
    assert!(admin.starts_with("hb_admin="));
    // Fixation defended: a cookie the attacker chose, presented at join, never
    // becomes the session - a fresh 256-bit token is minted server-side.
    let attacker = format!("hb_p_{tid}=ATTACKERFIXATIONVALUE0000000000000000000");
    let response = send(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(json!({ "display_name": "Fix Felix" }).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://homebracket.test"),
            ("cookie", attacker.as_str()),
        ],
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let minted = cookie_pair(&first_set_cookie(&response));
    assert_ne!(minted, attacker, "the presented value is never adopted");
    assert!(minted.starts_with(&format!("hb_p_{tid}=")));
    // The attacker value is dead on arrival: 401, and the browser is told to drop it (B8).
    let session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", attacker.as_str())],
    )
    .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
    let cleared = session
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    assert!(
        cleared.contains("Max-Age=0")
            && cleared.contains("HttpOnly")
            && cleared.contains("SameSite=Lax"),
        "{cleared}"
    );
}

// ---------------------------------------------------------------------------
// T15 - SSE events are scoped to their tournament and carry no secret fields
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t15_sse_events_scoped_to_tournament_and_no_secret_fields() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let (tid1, tid2) = (
        create_event_named(&app, &admin, "Stream One").await,
        create_event_named(&app, &admin, "Stream Two").await,
    );
    let ada = join_player(&app, &tid1, "Ada").await;
    let _bo = join_player(&app, &tid1, "Bo").await;
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid1}/start"),
        Some(&admin),
        json!({}),
    )
    .await;

    // Ada's live stream on event one.
    let response = get_with(
        &app,
        &format!("/api/t/{tid1}/events"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let opening = drain_frames(&mut stream, std::time::Duration::from_millis(200)).await;
    let snapshot = opening
        .iter()
        .find(|f| event_name(f) == "snapshot")
        .expect("opening snapshot");
    let snapshot: Value = serde_json::from_str(
        &snapshot
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .collect::<String>(),
    )
    .unwrap();
    assert_eq!(snapshot["tournament_id"], tid1);
    assert_eq!(
        snapshot["me"]["participant"]["id"], ada.pid,
        "the viewer sees their own me block"
    );

    // Mutations of event TWO (a join and a TV pin) must never reach event one's
    // stream: no foreign revision and - B8 - no tv_pinned on a tournament stream.
    let _zed = join_player(&app, &tid2, "Zed").await;
    let pin = mutate(
        &app,
        "POST",
        "/api/admin/tv-pin",
        Some(&admin),
        json!({ "tournament_id": tid2 }),
    )
    .await;
    assert_eq!(pin.status(), StatusCode::OK);
    let foreign = drain_frames(&mut stream, std::time::Duration::from_millis(400)).await;
    for frame in &foreign {
        let name = event_name(frame);
        assert_ne!(
            name, "tv_pinned",
            "B8: a tournament stream never forwards tv_pinned: {frame}"
        );
        if name == "revision" || name == "tournament.completed" {
            let data: Value = serde_json::from_str(
                &frame
                    .lines()
                    .filter_map(|l| l.strip_prefix("data: "))
                    .collect::<String>(),
            )
            .unwrap();
            assert_eq!(
                data["tournament_id"], tid1,
                "only this event's revisions: {frame}"
            );
        }
    }
    assert!(
        !foreign.iter().any(|f| event_name(f) == "revision"),
        "no revision for a foreign mutation"
    );

    // A mutation of event ONE reaches the stream: revision + fresh snapshot.
    let rename = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/tournaments/{tid1}/participants/{}", ada.pid),
        Some(&admin),
        json!({ "display_name": "Ada Marie" }),
    )
    .await;
    assert_eq!(rename.status(), StatusCode::OK);
    let own = drain_frames(&mut stream, std::time::Duration::from_millis(400)).await;
    let revision = own
        .iter()
        .find(|f| event_name(f) == "revision")
        .expect("own revision arrives");
    let data: Value = serde_json::from_str(
        &revision
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .collect::<String>(),
    )
    .unwrap();
    assert_eq!(data["tournament_id"], tid1);
    assert!(data["revision"].is_u64());
    assert!(
        own.iter().any(|f| event_name(f) == "snapshot"),
        "a snapshot follows the revision"
    );
    // PG19 / PG20: no frame ever carries a secret or a raw token.
    for frame in opening.iter().chain(own.iter()) {
        assert!(
            !frame.contains("token_hash") && !frame.contains(ada.cookie.split('=').nth(1).unwrap()),
            "secret leaked: {frame}"
        );
    }

    // B8: the moment Ada's session is revoked, the next revision downgrades me to null.
    let revoke = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid1}/participants/{}/sessions/revoke",
            ada.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(json_of(revoke).await["revoked_sessions"].as_u64(), Some(1));
    let bump = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/tournaments/{tid1}/participants/{}", _bo.pid),
        Some(&admin),
        json!({ "display_name": "Bo Two" }),
    )
    .await;
    assert_eq!(bump.status(), StatusCode::OK);
    let after = drain_frames(&mut stream, std::time::Duration::from_millis(400)).await;
    let snapshot = after
        .iter()
        .rev()
        .find(|f| event_name(f) == "snapshot")
        .expect("post-revocation snapshot");
    let data: Value = serde_json::from_str(
        &snapshot
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .collect::<String>(),
    )
    .unwrap();
    assert_eq!(
        data["me"],
        Value::Null,
        "a revoked viewer immediately loses the private me block"
    );
}

async fn create_event_named(app: &TestApp, admin: &str, name: &str) -> String {
    let response = mutate(
        app,
        "POST",
        "/api/admin/tournaments",
        Some(admin),
        json!({ "name": name }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_of(response).await["tournament"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------
// T16 - locked dependencies, no outbound HTTP client
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t16_locked_deps_and_no_outbound_http_client() {
    let server_manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = server_manifest
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let manifest = std::fs::read_to_string(server_manifest.join("Cargo.toml")).unwrap();
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("Cargo.lock is committed");
    // No outbound HTTP client is a direct dependency of the transport crate.
    for client in [
        "reqwest",
        "ureq",
        "surf",
        "isahc",
        "curl",
        "wget",
        "hyper-client",
        "awc",
    ] {
        assert!(
            !manifest.contains(&format!("{client} ="))
                && !manifest.contains(&format!("{client} = {{")),
            "hb-server must not depend on the outbound HTTP client {client}"
        );
    }
    // ...nor a transitive one: axum/hyper are servers, no client crate is locked.
    for client in ["reqwest", "ureq", "surf", "isahc", "curl"] {
        assert!(
            !lock.contains(&format!("name = \"{client}\"")),
            "{client} must not be in Cargo.lock"
        );
    }
    assert!(
        lock.contains("name = \"axum\""),
        "the lock file is the real one"
    );
    // Every direct dependency is pinned through the workspace (T16 "locked deps").
    for line in manifest
        .lines()
        .filter(|l| l.contains(" = { workspace = true }"))
    {
        let name = line.split('=').next().unwrap().trim();
        let workspace = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        let pinned = workspace
            .lines()
            .any(|l| l.trim_start().starts_with(&format!("{name} =")));
        assert!(pinned, "{name} must be pinned in [workspace.dependencies]");
    }
}

// ---------------------------------------------------------------------------
// AC-A7 - forged / tampered cookies are rejected and never stored raw
// ---------------------------------------------------------------------------

#[tokio::test]
async fn forged_cookie_tokens_rejected() {
    let scratch = tempfile::tempdir().unwrap();
    let db_path = scratch.path().join("homebracket.db");
    let (_keep, db_path, app) = app_with_db(db_path).await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Forged Cup", "format": "SWISS_TOP_CUT", "round_count": 1 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let other = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Other Cup" }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let ada = join_player(&app, &tid, "Ada").await;
    let _bo = join_player(&app, &tid, "Bo").await;
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let mid = active_match_id(&app, &tid).await;
    let conn = raw(&db_path);
    let sessions_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM participant_sessions", [], |r| {
            r.get(0)
        })
        .unwrap();
    let audit_before: i64 = conn
        .query_row("SELECT COUNT(*) FROM audit_events", [], |r| r.get(0))
        .unwrap();

    let ada_token = ada.cookie.split('=').nth(1).unwrap().to_string();
    let random_value = "Qm9ndXNUb2tlbl9SaXh0eV9CeXRlc19SaWdodF9IZXJlX0J5dGVz"
        .chars()
        .take(43)
        .collect::<String>();
    let forged = [
        format!("hb_p_{tid}={random_value}"), // random 256-bit value
        format!("hb_p_{tid}={}", &ada_token[..20]), // truncated token
        format!("hb_p_{other}={ada_token}"),  // another participant's token under another event
        format!("hb_p_{tid}=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"), // never issued
    ];
    for cookie in &forged {
        let session = get_with(
            &app,
            &format!("/api/t/{tid}/session"),
            &[("cookie", cookie.as_str())],
        )
        .await;
        assert_eq!(session.status(), StatusCode::UNAUTHORIZED, "{cookie}");
        let report = mutate(
            &app,
            "POST",
            &format!("/api/t/{tid}/matches/{mid}/report"),
            Some(cookie),
            json!({ "outcome": "WIN" }),
        )
        .await;
        assert_eq!(report.status(), StatusCode::UNAUTHORIZED, "{cookie}");
    }
    // Creates no session, stores nothing.
    let sessions_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM participant_sessions", [], |r| {
            r.get(0)
        })
        .unwrap();
    let audit_after: i64 = conn
        .query_row("SELECT COUNT(*) FROM audit_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sessions_after, sessions_before);
    assert_eq!(audit_after, audit_before);
    // Verification is by digest lookup: only SHA-256 hex is on disk, never a raw token.
    let hashes: Vec<String> = conn
        .prepare("SELECT token_hash FROM participant_sessions")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(hashes.len() >= 2);
    for hash in &hashes {
        assert_eq!(hash.len(), 64);
        assert!(
            hash.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "{hash}"
        );
        assert_ne!(hash, &ada_token);
    }
    let all_text = std::fs::read(db_path).unwrap();
    for raw_token in [&ada_token, random_value.as_str()] {
        assert!(
            !all_text
                .windows(raw_token.len())
                .any(|w| w == raw_token.as_bytes()),
            "raw token material on disk"
        );
    }
}

// ---------------------------------------------------------------------------
// C9 / AC-R5 - recovery refusals: identical 410 outside, exact reason inside
// ---------------------------------------------------------------------------

#[tokio::test]
async fn recovery_refusals_return_generic_410_and_record_reason_internally() {
    let scratch = tempfile::tempdir().unwrap();
    let db_path = scratch.path().join("homebracket.db");
    let (_keep, db_path, app) = app_with_db(db_path.clone()).await;
    let admin = login_admin(&app).await;
    let tid = {
        let response = mutate(
            &app,
            "POST",
            "/api/admin/tournaments",
            Some(&admin),
            json!({ "name": "Refusal Cup", "format": "SWISS_TOP_CUT", "round_count": 1 }),
        )
        .await;
        json_of(response).await["tournament"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let ada = join_player(&app, &tid, "Ada").await;
    let bo = join_player(&app, &tid, "Bo").await;
    let cy = join_player(&app, &tid, "Cy").await;
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    async fn redeem(app: &TestApp, code: &str) -> (StatusCode, Vec<u8>) {
        let response = mutate(
            app,
            "POST",
            "/api/recovery/redeem",
            None,
            json!({ "code": code }),
        )
        .await;
        (response.status(), bytes_of(response).await)
    }
    // Freeze the store clock at a fixed point so TTLs are exact (store clock seam).
    let now = app.state.store.now_ms();
    app.state.store.set_clock(Box::new(move || now));

    // MALFORMED: not 32 base64url characters (two shapes).
    let (status, canonical) = redeem(&app, "short").await;
    assert_eq!(status, StatusCode::GONE);
    let canonical_body = canonical.clone();
    let canonical: Value = serde_json::from_slice(&canonical).unwrap();
    assert_eq!(canonical["error"]["code"], "RECOVERY_UNAVAILABLE");
    assert!(
        canonical["error"]
            .get("details")
            .map(|d| d.is_null())
            .unwrap_or(true),
        "no details on the wire"
    );
    let (status, body) = redeem(&app, &format!("{}+", "A".repeat(31))).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(canonical_body, body, "byte-identical");

    // UNKNOWN: a well-formed code that was never issued.
    let (status, body) = redeem(&app, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA1").await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body);

    // EXPIRED: the row still exists but its 300 s TTL elapsed.
    let expired_code = issue_recovery(&app, &admin, &tid, &ada.pid).await;
    let later = now + 301_000;
    app.state.store.set_clock(Box::new(move || later));
    let (status, body) = redeem(&app, &expired_code).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body, "expired: byte-identical");

    // A successful redeem, then its replay: the redeemed row is gone -> UNKNOWN.
    let ok_code = issue_recovery(&app, &admin, &tid, &ada.pid).await;
    let success = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": ok_code }),
    )
    .await;
    assert_eq!(success.status(), StatusCode::OK);
    let (status, body) = redeem(&app, &ok_code).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body, "replay: byte-identical");

    // Drop and conclusion PURGE the participant's / event's tokens (AC-P1), so a
    // dropped participant's code resurfaces as UNKNOWN like any purged code.
    let dropped_code = issue_recovery(&app, &admin, &tid, &bo.pid).await;
    let drop = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/participants/{}/drop", bo.pid),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(drop.status(), StatusCode::OK);
    let (status, body) = redeem(&app, &dropped_code).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body);
    let conclude = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/conclude"),
        Some(&admin),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(conclude.status(), StatusCode::OK);

    // The two remaining reasons need a token row that OUTLIVES the status change -
    // impossible through the API by design (the purge removes the row first), so the
    // rows are planted directly with only their SHA-256 digest on disk.
    let conn = raw(&db_path);
    let plant = |code: &str, participant: &str, seed: u64| {
        use sha2::Digest as _;
        let hash = hex::encode(sha2::Sha256::digest(code.as_bytes()));
        conn.execute(
            "INSERT INTO recovery_tokens (id, tournament_id, participant_id, token_hash, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                uuid_v7(seed),
                tid,
                participant,
                hash,
                later,
                later + 300_000
            ],
        ).unwrap();
    };
    let not_active_code = "BBBBbbbbBBBBbbbbBBBBbbbbBBBBbb11".to_string();
    plant(&not_active_code, &bo.pid, 0xaaa1); // bo is DROPPED
    let (status, body) = redeem(&app, &not_active_code).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body);
    let not_in_progress_code = "CCCCccccCCCCccccCCCCccccCCCCcc22".to_string();
    plant(&not_in_progress_code, &cy.pid, 0xaaa2); // the event is COMPLETED
    let (status, body) = redeem(&app, &not_in_progress_code).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(body, canonical_body);

    // Inside: one RECOVERY_REDEEM_REFUSED row per refusal, each with the exact
    // internal reason and nothing else (never the code, never a hash).
    let rows: Vec<(Option<String>, String)> = conn
        .prepare("SELECT tournament_id, detail_json FROM audit_events WHERE action = 'RECOVERY_REDEEM_REFUSED' ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        rows.len(),
        8,
        "2 malformed + unknown + expired + replay + purged-by-drop + not-active + not-in-progress"
    );
    let mut reasons: Vec<String> = Vec::new();
    for (tournament_id, detail) in &rows {
        let detail: Value = serde_json::from_str(detail).unwrap();
        assert_eq!(
            detail.as_object().unwrap().len(),
            1,
            "detail holds the reason only: {detail}"
        );
        let reason = detail["reason"].as_str().unwrap().to_string();
        for code in [
            &expired_code,
            &ok_code,
            &dropped_code,
            &not_active_code,
            &not_in_progress_code,
            "short",
        ] {
            assert!(
                !detail.to_string().contains(code),
                "the code never reaches the audit log"
            );
        }
        // MALFORMED and UNKNOWN rows are global; attributed rows name the event.
        match reason.as_str() {
            "MALFORMED" | "UNKNOWN" => assert!(tournament_id.is_none(), "{reason} is global"),
            other => assert_eq!(
                tournament_id.as_deref(),
                Some(tid.as_str()),
                "{other} is attributed to the token's event"
            ),
        }
        reasons.push(reason);
    }
    reasons.sort();
    assert_eq!(
        reasons,
        vec![
            "EXPIRED",
            "MALFORMED",
            "MALFORMED",
            "PARTICIPANT_NOT_ACTIVE",
            "TOURNAMENT_NOT_IN_PROGRESS",
            "UNKNOWN",
            "UNKNOWN",
            "UNKNOWN"
        ]
    );
}

/// A syntactically valid lowercase UUIDv7 for a planted row.
fn uuid_v7(seed: u64) -> String {
    format!("01900000-0000-7000-8000-{seed:012x}")
}
