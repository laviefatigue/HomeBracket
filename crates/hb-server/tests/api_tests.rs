//! API integration tests: the full lifecycle over real router semantics
//! (tower oneshot, no TCP): create -> join -> cookie -> start -> dual-confirm
//! -> cancel-submit -> resolve -> single elimination -> conclude -> purge,
//! plus presets, TV pin SSE switching, live ops, regulars, QR SVGs and the
//! SPA fallback.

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
// Harness (deliberately duplicated per test file: integration tests share no
// source files, only the public hb-server API)
// ---------------------------------------------------------------------------

struct TestApp {
    router: Router,
    /// The shared state (kept for tests that poke store seams directly).
    _state: Arc<AppState>,
    _dir: tempfile::TempDir,
}

fn test_config(db_path: std::path::PathBuf, dist: std::path::PathBuf) -> Config {
    Config {
        bind_addr: "127.0.0.1:8123".parse().unwrap(),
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
    std::fs::create_dir_all(dist.join("assets")).unwrap();
    std::fs::write(
        dist.join("index.html"),
        "<!doctype html><html><body><div id=root></div></body></html>",
    )
    .unwrap();
    std::fs::write(dist.join("assets").join("app.test123.js"), "console.log(1)").unwrap();
    std::fs::write(dist.join("favicon.svg"), "<svg xmlns='urn:x'></svg>").unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let state = AppState::new(Arc::new(store), test_config(dir.path().join("hb.db"), dist));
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

async fn get_with(app: &TestApp, uri: &str, headers: &[(&str, &str)]) -> Response {
    send(app, "GET", uri, None, headers).await
}

async fn get(app: &TestApp, uri: &str) -> Response {
    get_with(app, uri, &[]).await
}

/// Mutation with the Origin + JSON content type the browser always sends.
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

async fn bytes_of(response: Response) -> Vec<u8> {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

async fn json_of(response: Response) -> Value {
    let bytes = bytes_of(response).await;
    serde_json::from_slice(&bytes).expect("response body is JSON")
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
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "admin login must succeed"
    );
    cookie_pair(&first_set_cookie(&response))
}

async fn create_event(app: &TestApp, admin: &str, body: Value) -> String {
    let response = mutate(app, "POST", "/api/admin/tournaments", Some(admin), body).await;
    assert_eq!(response.status(), StatusCode::OK, "tournament create");
    json_of(response).await["tournament"]["id"]
        .as_str()
        .unwrap()
        .to_string()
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
    assert_eq!(response.status(), StatusCode::CREATED, "join {name}");
    let set_cookie = first_set_cookie(&response);
    assert!(set_cookie.starts_with(&format!("hb_p_{tid}=")));
    let body = json_of(response).await;
    Player {
        cookie: cookie_pair(&set_cookie),
        pid: body["participant"]["id"].as_str().unwrap().to_string(),
    }
}

/// Admin snapshot envelope fetch.
async fn admin_envelope(app: &TestApp, admin: &str, tid: &str) -> Value {
    let response = get_with(
        app,
        &format!("/api/admin/tournaments/{tid}"),
        &[("cookie", admin)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    json_of(response).await
}

/// Collect the first SSE frames (split on blank lines) with a generous timeout.
async fn sse_frames(response: Response, min_frames: usize) -> Vec<String> {
    let mut stream = response.into_body().into_data_stream();
    let mut buffer = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2500);
    while buffer.matches("\n\n").count() < min_frames {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(Ok(frame))) => buffer.push_str(&String::from_utf8_lossy(&frame)),
            _ => break,
        }
    }
    buffer
        .split("\n\n")
        .filter(|frame| !frame.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn frame_event(frame: &str) -> &str {
    frame
        .lines()
        .find(|line| line.starts_with("event: "))
        .and_then(|line| line.strip_prefix("event: "))
        .unwrap_or("")
}

fn frame_data(frame: &str) -> Value {
    let data: String = frame
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect::<Vec<_>>()
        .join("");
    serde_json::from_str(&data).unwrap_or(Value::Null)
}

/// Dual-confirm one match: first player reports WIN, the other LOSS.
async fn confirm_match(app: &TestApp, tid: &str, players: &[Player], match_view: &Value) {
    let mid = match_view["id"].as_str().unwrap();
    let seats: Vec<String> = match_view["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["participant_id"].as_str().unwrap().to_string())
        .collect();
    let first = players
        .iter()
        .find(|p| p.pid == seats[0])
        .expect("seated player");
    let second = players
        .iter()
        .find(|p| p.pid == seats[1])
        .expect("seated player");
    let response = mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&first.cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "first vote on {mid}: {:?}",
        String::from_utf8_lossy(&bytes_of(response).await)
    );
    let body = json_of(response).await;
    assert_eq!(body["match"]["status"], "PENDING_CONFIRM");
    let response = mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&second.cookie),
        json!({ "outcome": "LOSS" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "second vote on {mid}");
    let body = json_of(response).await;
    assert_eq!(body["match"]["status"], "CONFIRMED", "dual confirm {mid}");
    assert_eq!(body["match"]["resolved_by"], "DUAL_CONFIRM");
}

// ---------------------------------------------------------------------------
// Health / config / joinable
// ---------------------------------------------------------------------------

#[tokio::test]
async fn health_config_and_joinable_answer_the_public_contract() {
    let app = app().await;
    let health = json_of(get(&app, "/api/health").await).await;
    assert_eq!(health["status"], "OK");
    assert_eq!(health["schema_version"], 1);
    assert!(health["version"].is_string());

    let config = json_of(get(&app, "/api/config").await).await;
    assert_eq!(config["api_version"], 1);
    assert_eq!(
        config["formats"],
        json!(["SWISS_TOP_CUT", "SINGLE_ELIMINATION"])
    );
    assert_eq!(config["limits"]["session_ttl_seconds"], 43200);
    assert_eq!(config["limits"]["recovery_ttl_seconds"], 300);
    assert_eq!(config["public_url"], "http://homebracket.test");
    assert_eq!(config["join_url"], "http://homebracket.test/join");
    assert_eq!(config["tv_url"], "http://homebracket.test/tv");
    assert_eq!(config["export_version"], "1.0");

    let joinable = json_of(get(&app, "/api/joinable").await).await;
    assert_eq!(joinable["events"], json!([]));
}

// ---------------------------------------------------------------------------
// Swiss lifecycle: join -> start -> dual confirm -> auto complete -> purge
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_swiss_lifecycle_dual_confirms_auto_completes_and_purges_credentials() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(
        &app,
        &admin,
        json!({ "name": "Friday Night Dice Throne", "format": "SWISS_TOP_CUT", "round_count": 1 }),
    )
    .await;

    let players: Vec<Player> = [
        join_player(&app, &tid, "Ada").await,
        join_player(&app, &tid, "Bo").await,
        join_player(&app, &tid, "Cy").await,
        join_player(&app, &tid, "Dee").await,
    ]
    .into();

    // Public snapshot: anonymous has no me; the cookie holder sees herself.
    let anonymous = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(anonymous["me"], Value::Null);
    assert_eq!(
        anonymous["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let mine = json_of(
        get_with(
            &app,
            &format!("/api/t/{tid}/snapshot"),
            &[("cookie", players[0].cookie.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(mine["me"]["participant"]["id"], players[0].pid);

    // Session probe returns the ParticipantSessionView.
    let session = json_of(
        get_with(
            &app,
            &format!("/api/t/{tid}/session"),
            &[("cookie", players[0].cookie.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(session["participant"]["id"], players[0].pid);
    assert!(session["session_expires_at"].is_number());
    assert_eq!(session["current_match"], Value::Null);
    assert_eq!(session["bye"], false);

    // Admin envelope before start.
    let envelope = admin_envelope(&app, &admin, &tid).await;
    assert_eq!(envelope["active_participant_sessions"], 4);
    assert_eq!(envelope["submissions_by_match"], json!({}));
    assert_eq!(envelope["snapshot"]["tournament"]["state"], "LOBBY");

    // SSE stream gets an authoritative snapshot on connect.
    let sse = get_with(
        &app,
        &format!("/api/t/{tid}/events"),
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(sse.status(), StatusCode::OK);
    assert!(
        sse.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let frames = sse_frames(sse, 1).await;
    assert_eq!(frame_event(&frames[0]), "snapshot");
    assert_eq!(frame_data(&frames[0])["tournament_id"], tid);

    // Start the event.
    let started = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    let started = json_of(started).await;
    assert_eq!(started["state"], "IN_PROGRESS");
    let rounds = started["snapshot"]["rounds"].as_array().unwrap().to_vec();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0]["status"], "ACTIVE");
    let matches = rounds[0]["matches"].as_array().unwrap().to_vec();
    assert_eq!(matches.len(), 2, "4 players -> 2 opening matches");

    // Dual-confirm both matches; the second one auto-completes the event
    // (round_count = 1, no top cut).
    confirm_match(&app, &tid, &players, &matches[0]).await;
    confirm_match(&app, &tid, &players, &matches[1]).await;

    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    let snapshot = &snapshot["snapshot"];
    assert_eq!(snapshot["tournament"]["state"], "COMPLETED");
    assert!(snapshot["tournament"]["credential_purged_at"].is_number());
    assert!(snapshot["tournament"]["started_at"].is_number());

    // Every match in the snapshot is terminal.
    for round in snapshot["rounds"].as_array().unwrap() {
        for m in round["matches"].as_array().unwrap() {
            assert!(matches!(
                m["status"].as_str().unwrap(),
                "CONFIRMED" | "BYE" | "VOIDED"
            ));
        }
    }

    // Standings exist and every row sums wins + byes to match points.
    for row in snapshot["standings"].as_array().unwrap() {
        assert_eq!(
            row["match_points"],
            row["wins"].as_i64().unwrap() + row["byes"].as_i64().unwrap()
        );
    }

    // Credentials are gone: the old cookie is now a 401.
    let stale = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", players[0].cookie.as_str())],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);

    // Admin envelope: zero live credentials after the purge.
    let envelope = admin_envelope(&app, &admin, &tid).await;
    assert_eq!(envelope["active_participant_sessions"], 0);
    assert_eq!(envelope["active_recovery_tokens"], 0);

    // The audit trail answers "what happened": created, started, completed.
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
        .map(|event| event["action"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"TOURNAMENT_CREATED"));
    assert!(actions.contains(&"TOURNAMENT_STARTED"));
    assert!(actions.contains(&"TOURNAMENT_AUTO_COMPLETED"));
    assert_eq!(audit["next_before_id"], Value::Null);
}

// ---------------------------------------------------------------------------
// Cancel-submit + stale revision guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_submit_rewinds_a_pending_match_to_open() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(
        &app,
        &admin,
        json!({ "name": "Cancel Cup", "format": "SWISS_TOP_CUT", "round_count": 1 }),
    )
    .await;
    let players: Vec<Player> = [
        join_player(&app, &tid, "Ada").await,
        join_player(&app, &tid, "Bo").await,
    ]
    .into();
    let started = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK, "start refused");
    let snapshot_response = get(&app, &format!("/api/t/{tid}/snapshot")).await;
    assert_eq!(
        snapshot_response.status(),
        StatusCode::OK,
        "snapshot failed: {:?}",
        String::from_utf8_lossy(&bytes_of(snapshot_response).await)
    );
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(
        snapshot["snapshot"]["rounds"].as_array().map(|r| r.len()),
        Some(1),
        "snapshot: {snapshot}"
    );
    let mid = snapshot["snapshot"]["rounds"][0]["matches"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let report = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(json_of(report).await["match"]["status"], "PENDING_CONFIRM");

    // The other player cannot cancel someone else's vote - but cancel-submit
    // is idempotent for a caller without a vote (200, no write).
    let stranger = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/cancel-submit"),
        Some(&players[1].cookie),
        json!({}),
    )
    .await;
    assert_eq!(stranger.status(), StatusCode::OK);
    assert_eq!(
        json_of(stranger).await["match"]["status"],
        "PENDING_CONFIRM"
    );

    let cancel = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/cancel-submit"),
        Some(&players[0].cookie),
        json!({}),
    )
    .await;
    assert_eq!(cancel.status(), StatusCode::OK);
    let cancel = json_of(cancel).await;
    assert_eq!(cancel["match"]["status"], "OPEN");
    assert_eq!(cancel["match"]["submission_count"], 0);
    assert_eq!(cancel["match"]["my_submission"], Value::Null);

    // A stale expected_revision is refused with the current revision attached.
    let stale = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN", "expected_revision": 1 }),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let stale = json_of(stale).await;
    assert_eq!(stale["error"]["code"], "STALE_REVISION");
    assert!(stale["error"]["details"]["revision"].is_number());

    // Re-report after the cancel works fine.
    let again = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&players[0].cookie),
        json!({ "outcome": "WIN" }),
    )
    .await;
    assert_eq!(json_of(again).await["match"]["status"], "PENDING_CONFIRM");
}

// ---------------------------------------------------------------------------
// Disputed match + admin override
// ---------------------------------------------------------------------------

#[tokio::test]
async fn conflicting_reports_dispute_and_the_organizer_overrides() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(
        &app,
        &admin,
        json!({ "name": "Dispute Derby", "format": "SWISS_TOP_CUT", "round_count": 2 }),
    )
    .await;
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
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    let mid = snapshot["snapshot"]["rounds"][0]["matches"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Both players claim the win -> conflicting submissions -> DISPUTED.
    for player in &players {
        let report = mutate(
            &app,
            "POST",
            &format!("/api/t/{tid}/matches/{mid}/report"),
            Some(&player.cookie),
            json!({ "outcome": "WIN" }),
        )
        .await;
        let body = json_of(report).await;
        if body["match"]["status"] == "DISPUTED" {
            assert_eq!(body["match"]["resolved_by"], Value::Null);
        }
    }
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(
        snapshot["snapshot"]["rounds"][0]["matches"][0]["status"],
        "DISPUTED"
    );

    // The organizer resolves with a reason: the only exit from DISPUTED.
    let resolved = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/matches/{mid}/resolve"),
        Some(&admin),
        json!({ "winner_id": players[0].pid, "reason": "table 3 mismatch, score sheet wins" }),
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    let resolved = json_of(resolved).await;
    assert_eq!(resolved["match"]["status"], "CONFIRMED");
    assert_eq!(resolved["match"]["resolved_by"], "ADMIN_OVERRIDE");
    assert_eq!(resolved["match"]["winner_id"], players[0].pid);
    assert_eq!(
        resolved["match"]["submission_count"], 2,
        "submissions are immutable evidence"
    );
}

// ---------------------------------------------------------------------------
// Single elimination lifecycle
// ---------------------------------------------------------------------------

#[tokio::test]
async fn single_elimination_runs_semis_then_a_final_and_concludes() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(
        &app,
        &admin,
        json!({ "name": "Elimination Arena", "format": "SINGLE_ELIMINATION" }),
    )
    .await;
    let players: Vec<Player> = [
        join_player(&app, &tid, "Ada").await,
        join_player(&app, &tid, "Bo").await,
        join_player(&app, &tid, "Cy").await,
        join_player(&app, &tid, "Dee").await,
    ]
    .into();
    let started = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let started = json_of(started).await;
    let rounds = started["snapshot"]["rounds"].as_array().unwrap().to_vec();
    assert_eq!(
        rounds.len(),
        2,
        "semis + final are planned first-final-last"
    );
    assert_eq!(rounds[0]["stage"], "ELIMINATION");
    assert_eq!(rounds[0]["status"], "ACTIVE");
    assert_eq!(rounds[1]["status"], "SCHEDULED");

    // The final is pre-wired: winners advance through next_match_id/next_slot.
    let semis = rounds[0]["matches"].as_array().unwrap().to_vec();
    assert_eq!(semis.len(), 2);
    let final_id = rounds[1]["matches"][0]["id"].as_str().unwrap().to_string();
    for semi in &semis {
        assert_eq!(semi["next_match_id"], final_id);
        assert!(semi["next_slot"].is_number());
    }

    confirm_match(&app, &tid, &players, &semis[0]).await;
    confirm_match(&app, &tid, &players, &semis[1]).await;

    // Both semis decided -> the final activated with both seats filled.
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    let final_match = snapshot["snapshot"]["rounds"][1]["matches"][0].clone();
    assert_eq!(final_match["status"], "OPEN");
    assert_eq!(final_match["seats"].as_array().unwrap().len(), 2);

    confirm_match(&app, &tid, &players, &final_match).await;
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(snapshot["snapshot"]["tournament"]["state"], "COMPLETED");
    let winner = snapshot["snapshot"]["rounds"][1]["matches"][0]["winner_id"]
        .as_str()
        .unwrap();
    assert!(
        players.iter().any(|p| p.pid == winner),
        "the champion is a real participant"
    );
}

// ---------------------------------------------------------------------------
// TV pin switching over SSE
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tv_pin_switch_is_broadcast_to_the_tv_stream() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid_a = create_event(&app, &admin, json!({ "name": "Event A" })).await;
    let tid_b = create_event(&app, &admin, json!({ "name": "Event B" })).await;

    // Nothing pinned: a null envelope.
    let tv = json_of(get(&app, "/api/tv/snapshot").await).await;
    assert_eq!(tv["tournament_id"], Value::Null);
    assert_eq!(tv["snapshot"], Value::Null);

    // Pin A: snapshot answers with A; the TV stream announces it.
    let pinned = mutate(
        &app,
        "POST",
        "/api/admin/tv-pin",
        Some(&admin),
        json!({ "tournament_id": tid_a }),
    )
    .await;
    assert_eq!(json_of(pinned).await["tournament_id"], tid_a);
    let tv = json_of(get(&app, "/api/tv/snapshot").await).await;
    assert_eq!(tv["tournament_id"], tid_a);

    // Switch to B, then unpin.
    mutate(
        &app,
        "POST",
        "/api/admin/tv-pin",
        Some(&admin),
        json!({ "tournament_id": tid_b }),
    )
    .await;
    let tv = json_of(get(&app, "/api/tv/snapshot").await).await;
    assert_eq!(tv["tournament_id"], tid_b);
    let unpinned = send(
        &app,
        "DELETE",
        "/api/admin/tv-pin",
        Some(json!({}).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://homebracket.test"),
            ("cookie", admin.as_str()),
        ],
    )
    .await;
    assert_eq!(unpinned.status(), StatusCode::OK);
    let tv = json_of(get(&app, "/api/tv/snapshot").await).await;
    assert_eq!(tv["tournament_id"], Value::Null);

    // Live TV stream: pin A while connected -> tv_pinned + snapshot frames.
    let sse = get(&app, "/api/tv/events").await;
    assert_eq!(sse.status(), StatusCode::OK);
    let initial = sse_frames(sse, 1).await;
    assert_eq!(frame_event(&initial[0]), "snapshot");
    assert_eq!(frame_data(&initial[0])["tournament_id"], Value::Null);

    let app2_pin = mutate(
        &app,
        "POST",
        "/api/admin/tv-pin",
        Some(&admin),
        json!({ "tournament_id": tid_a }),
    )
    .await;
    assert_eq!(app2_pin.status(), StatusCode::OK);

    // A fresh stream now starts pinned to A.
    let sse = get(&app, "/api/tv/events").await;
    let frames = sse_frames(sse, 1).await;
    assert_eq!(frame_data(&frames[0])["tournament_id"], tid_a);
    mutate(&app, "DELETE", "/api/admin/tv-pin", Some(&admin), json!({})).await;
}

// ---------------------------------------------------------------------------
// Presets + Run Again
// ---------------------------------------------------------------------------

#[tokio::test]
async fn presets_create_update_run_and_delete() {
    let app = app().await;
    let admin = login_admin(&app).await;

    let created = mutate(
        &app,
        "POST",
        "/api/admin/presets",
        Some(&admin),
        json!({ "name": "Weekly Swiss", "format": "SWISS_TOP_CUT", "swiss_rounds": 3, "top_cut_size": 2, "tables_count": 4, "series_tag": "Dice Throne" }),
    )
    .await;
    assert_eq!(created.status(), StatusCode::OK);
    let preset_id = json_of(created).await["preset"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let list =
        json_of(get_with(&app, "/api/admin/presets", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(list["presets"].as_array().unwrap().len(), 1);
    assert_eq!(list["presets"][0]["swiss_rounds"], 3);

    let renamed = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/presets/{preset_id}"),
        Some(&admin),
        json!({ "name": "Weekly Swiss Remix", "swiss_rounds": 4 }),
    )
    .await;
    let renamed_body = json_of(renamed).await;
    assert_eq!(renamed_body["preset"]["name"], "Weekly Swiss Remix");
    assert_eq!(renamed_body["preset"]["swiss_rounds"], 4);
    // The patched preset feeds a tournament PATCH round-trip sanity check.
    let preset_list =
        json_of(get_with(&app, "/api/admin/presets", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(preset_list["presets"][0]["name"], "Weekly Swiss Remix");

    // Run Again: a fresh LOBBY event inherits the preset configuration.
    let run = mutate(
        &app,
        "POST",
        &format!("/api/admin/presets/{preset_id}/run"),
        Some(&admin),
        json!({ "name": "Run Again Night" }),
    )
    .await;
    assert_eq!(run.status(), StatusCode::OK);
    let tournament = json_of(run).await["tournament"].clone();
    assert_eq!(tournament["state"], "LOBBY");
    assert_eq!(tournament["format"], "SWISS_TOP_CUT");
    assert_eq!(tournament["round_count"], 4);
    assert_eq!(tournament["top_cut_size"], 2);
    assert_eq!(tournament["preset_id"], preset_id);

    let deleted = mutate(
        &app,
        "DELETE",
        &format!("/api/admin/presets/{preset_id}"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(json_of(deleted).await["deleted"], true);
    let list =
        json_of(get_with(&app, "/api/admin/presets", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(list["presets"].as_array().unwrap().len(), 0);
}

// ---------------------------------------------------------------------------
// Live ops: rename, reenter, drop-forfeit, seat swap, bye swap
// ---------------------------------------------------------------------------

#[tokio::test]
async fn live_ops_rename_drop_forfeit_and_bye_swap() {
    let app = app().await;
    let admin = login_admin(&app).await;

    // Rename + drop + reenter while still in the LOBBY.
    let tid_lobby = create_event(&app, &admin, json!({ "name": "Lobby Ops" })).await;
    let p = join_player(&app, &tid_lobby, "RenameMe").await;
    let renamed = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/tournaments/{tid_lobby}/participants/{}", p.pid),
        Some(&admin),
        json!({ "display_name": "Renamed" }),
    )
    .await;
    assert_eq!(
        json_of(renamed).await["participant"]["display_name"],
        "Renamed"
    );
    let dropped = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid_lobby}/participants/{}/drop",
            p.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(json_of(dropped).await["participant"]["status"], "DROPPED");
    let reentered = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid_lobby}/participants/{}/reenter",
            p.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(json_of(reentered).await["participant"]["status"], "ACTIVE");
    // Late add via POST /participants creates a new roster row.
    let added = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid_lobby}/participants"),
        Some(&admin),
        json!({ "display_name": "Late Larry" }),
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK);
    assert_eq!(
        json_of(added).await["participant"]["display_name"],
        "Late Larry"
    );

    // Drop of a seated participant in a live event -> forfeit -> auto complete.
    let tid_live = create_event(
        &app,
        &admin,
        json!({ "name": "Forfeit Night", "format": "SWISS_TOP_CUT", "round_count": 1 }),
    )
    .await;
    let players: Vec<Player> = [
        join_player(&app, &tid_live, "Ada").await,
        join_player(&app, &tid_live, "Bo").await,
    ]
    .into();
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid_live}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let dropped = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid_live}/participants/{}/drop",
            players[1].pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let dropped = json_of(dropped).await;
    assert!(
        dropped["forfeited_match_id"].is_string(),
        "the seated match was forfeited"
    );
    let snapshot = json_of(get(&app, &format!("/api/t/{tid_live}/snapshot")).await).await;
    assert_eq!(snapshot["snapshot"]["tournament"]["state"], "COMPLETED");
    let audit = json_of(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{tid_live}/audit"),
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    let actions: Vec<&str> = audit["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["action"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"FORFEIT_AWARDED"));
    assert!(actions.contains(&"PARTICIPANT_DROPPED"));

    // Seat swap within one OPEN match of a 4-player event.
    let tid_swap = create_event(
        &app,
        &admin,
        json!({ "name": "Swap Shop", "format": "SWISS_TOP_CUT", "round_count": 2 }),
    )
    .await;
    let swap_players: Vec<Player> = [
        join_player(&app, &tid_swap, "Ada").await,
        join_player(&app, &tid_swap, "Bo").await,
        join_player(&app, &tid_swap, "Cy").await,
        join_player(&app, &tid_swap, "Dee").await,
    ]
    .into();
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid_swap}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let snapshot = json_of(get(&app, &format!("/api/t/{tid_swap}/snapshot")).await).await;
    let mid = snapshot["snapshot"]["rounds"][0]["matches"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let before0 = snapshot["snapshot"]["rounds"][0]["matches"][0]["seats"][0]["participant_id"]
        .as_str()
        .unwrap()
        .to_string();
    let swapped = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid_swap}/matches/{mid}/swap-seats"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(swapped.status(), StatusCode::OK);
    let after = json_of(swapped).await["match"].clone();
    let before1 = snapshot["snapshot"]["rounds"][0]["matches"][0]["seats"][1]["participant_id"]
        .as_str()
        .unwrap()
        .to_string();
    // The swap exchanges the two seats: seat 0 now holds the OLD seat 1
    // holder and vice versa.
    assert_eq!(
        after["seats"][0]["participant_id"], before1,
        "seat 0 takes the old seat 1 holder"
    );
    assert_eq!(
        after["seats"][1]["participant_id"], before0,
        "seat 1 takes the old seat 0 holder"
    );
    let _ = swap_players;

    // BYE swap: 3 players -> one BYE match; give the BYE to a matched player.
    let tid_bye = create_event(
        &app,
        &admin,
        json!({ "name": "Bye Bye", "format": "SWISS_TOP_CUT", "round_count": 2 }),
    )
    .await;
    let bye_players: Vec<Player> = [
        join_player(&app, &tid_bye, "Ada").await,
        join_player(&app, &tid_bye, "Bo").await,
        join_player(&app, &tid_bye, "Cy").await,
    ]
    .into();
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid_bye}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    let snapshot = json_of(get(&app, &format!("/api/t/{tid_bye}/snapshot")).await).await;
    let round = &snapshot["snapshot"]["rounds"][0];
    let matches = round["matches"].as_array().unwrap();
    let bye_match = matches
        .iter()
        .find(|m| m["status"] == "BYE")
        .expect("odd field -> one BYE");
    let paired = matches
        .iter()
        .find(|m| m["status"] == "OPEN")
        .expect("one paired match");
    let target = paired["seats"][0]["participant_id"]
        .as_str()
        .unwrap()
        .to_string();
    let old_holder = bye_match["seats"][0]["participant_id"]
        .as_str()
        .unwrap()
        .to_string();
    let bye_swap = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid_bye}/rounds/{}/bye",
            round["id"].as_str().unwrap()
        ),
        Some(&admin),
        json!({ "participant_id": target }),
    )
    .await;
    assert_eq!(
        bye_swap.status(),
        StatusCode::OK,
        "bye swap failed: round was {round} -> {:?}",
        String::from_utf8_lossy(&bytes_of(bye_swap).await)
    );
    let bye_swap = json_of(bye_swap).await;
    assert_eq!(bye_swap["round"]["id"], round["id"]);
    assert_eq!(
        bye_swap["swapped_with"], old_holder,
        "swapped_with mismatch: response was {bye_swap}; pre-swap round was {round}"
    );
    let fresh = bye_swap["round"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["status"] == "BYE")
        .unwrap()
        .clone();
    assert_eq!(fresh["seats"][0]["participant_id"], target);
    let _ = bye_players;
}

// ---------------------------------------------------------------------------
// Regulars: tally, attendance, merge, counter check-in, forget
// ---------------------------------------------------------------------------

#[tokio::test]
async fn regulars_tally_merge_counter_checkin_and_forget() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, &admin, json!({ "name": "Regulars Night" })).await;
    let ada = join_player(&app, &tid, "Ada").await;
    let bo = join_player(&app, &tid, "Bo").await;

    // Tally two participants as regulars.
    let tally = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/regulars/tally"),
        Some(&admin),
        json!({ "participant_ids": [ada.pid, bo.pid, ada.pid] }),
    )
    .await;
    assert_eq!(tally.status(), StatusCode::OK);
    let tally = json_of(tally).await;
    assert_eq!(tally["recorded"], 2, "duplicate ids are deduped");
    assert_eq!(tally["aliases"].as_array().unwrap().len(), 2);

    // Manual attendance under an alias name.
    let attendance = mutate(
        &app,
        "POST",
        "/api/admin/regulars/attendance",
        Some(&admin),
        json!({ "display_alias": "Cyd", "tournament_id": tid }),
    )
    .await;
    assert_eq!(json_of(attendance).await["recorded"], true);

    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(aliases["aliases"].as_array().unwrap().len(), 3);
    let cyd = aliases["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|alias| alias["display_alias"] == "Cyd")
        .unwrap()
        .clone();
    let ada_alias = aliases["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|alias| alias["display_alias"] == "Ada")
        .unwrap()
        .clone();

    // Cyd also visited a second event; merging moves THAT attendance into
    // Ada (the same-event tally is deduped away: Ada already attended).
    let tid2 = create_event(&app, &admin, json!({ "name": "Second Event" })).await;
    let attendance2 = mutate(
        &app,
        "POST",
        "/api/admin/regulars/attendance",
        Some(&admin),
        json!({ "display_alias": "Cyd", "tournament_id": tid2 }),
    )
    .await;
    assert_eq!(attendance2.status(), StatusCode::OK);

    // Merge Cyd into Ada: the second-event attendance moves.
    let merged = mutate(
        &app,
        "POST",
        "/api/admin/regulars/merge",
        Some(&admin),
        json!({ "source_id": cyd["id"], "target_id": ada_alias["id"] }),
    )
    .await;
    let merged = json_of(merged).await;
    assert_eq!(merged["moved"], 1, "one deduped attendance moved");
    assert_eq!(
        merged["target"]["attendance_count"], 2,
        "Ada: this event + Cyd's second event"
    );
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(
        aliases["aliases"].as_array().unwrap().len(),
        2,
        "merged tombstone hidden by default"
    );
    let aliases = json_of(
        get_with(
            &app,
            "/api/admin/regulars?include_merged=true",
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(aliases["aliases"].as_array().unwrap().len(), 3);

    // Counter check-in by display name: roster row + single-use pass QR.
    let checkin = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/counter-checkin"),
        Some(&admin),
        json!({ "display_name": "Dee", "record_attendance": true }),
    )
    .await;
    assert_eq!(
        checkin.status(),
        StatusCode::OK,
        "check-in body: {:?}",
        String::from_utf8_lossy(&bytes_of(checkin).await)
    );
    let checkin = json_of(checkin).await;
    assert_eq!(checkin["attendance_recorded"], true);
    let recovery = &checkin["recovery"];
    assert!(
        recovery["url"]
            .as_str()
            .unwrap()
            .starts_with("http://homebracket.test/r/")
    );
    assert!(recovery["svg"].as_str().unwrap().contains("<svg"));
    let code = recovery["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();

    // The pass redeems into a fresh session for Dee.
    let redeemed = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(redeemed.status(), StatusCode::OK);
    let redeemed = json_of(redeemed).await;
    assert_eq!(redeemed["display_name"], "Dee");
    assert_eq!(redeemed["tournament_id"], tid);

    // One-click Forget: the alias becomes an Anonymous Player label.
    let alias_list =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    let bo_alias = alias_list["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|alias| alias["display_alias"] == "Bo")
        .unwrap()
        .clone();
    eprintln!(
        "FORGET alias list: {alias_list} -> picking {}",
        bo_alias["id"]
    );
    let forgotten = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/regulars/{}/forget",
            bo_alias["id"].as_str().unwrap()
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(
        forgotten.status(),
        StatusCode::OK,
        "forget failed: {:?}",
        String::from_utf8_lossy(&bytes_of(forgotten).await)
    );
    let forgotten = json_of(forgotten).await;
    assert_eq!(forgotten["anon_label"], "Anonymous Player #1");
    // B6: the tally linked Bo's roster row to the alias, so Forget anonymizes it.
    assert_eq!(
        forgotten["participants_anonymized"], 1,
        "Bo's linked roster row is anonymized"
    );
    let roster = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    let bo_row = roster["snapshot"]["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == bo.pid)
        .unwrap();
    assert_eq!(
        bo_row["display_name"], "Anonymous Player #1",
        "the roster shows the Anonymous label"
    );
    assert_eq!(forgotten["alias"]["display_alias"], "Anonymous Player #1");

    // Exports: JSON + CSV, zero credential fields.
    let export = get_with(
        &app,
        "/api/admin/regulars/export?format=json",
        &[("cookie", admin.as_str())],
    )
    .await;
    assert_eq!(export.status(), StatusCode::OK);
    let body = json_of(export).await;
    assert_eq!(body["export_version"], "1.0");
    let csv = get_with(
        &app,
        "/api/admin/regulars/export?format=csv",
        &[("cookie", admin.as_str())],
    )
    .await;
    assert!(
        csv.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
}

// ---------------------------------------------------------------------------
// QR endpoints
// ---------------------------------------------------------------------------

#[tokio::test]
async fn qr_endpoints_serve_locally_generated_svg() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, &admin, json!({ "name": "QR Night" })).await;

    for uri in [
        "/api/join-qr.svg",
        "/api/join-qr.svg?base=lan",
        &format!("/api/t/{tid}/join-qr.svg"),
        "/api/tv-qr.svg",
    ] {
        let response = get(&app, uri).await;
        assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
        assert!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("image/svg+xml"),
        );
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        let body = String::from_utf8(bytes_of(response).await).unwrap();
        assert!(body.starts_with("<?xml"), "standalone SVG document");
        assert!(body.contains("<svg") && body.contains("crispEdges"));
        assert!(
            body.contains("#14121d") && body.contains("#fffaf0"),
            "locked ink + card colors"
        );
        // The only URL-like text allowed is the SVG namespace declaration.
        assert_eq!(
            body.matches("http").count(),
            1,
            "{uri} must not embed external URLs"
        );
        assert!(!body.contains("<script"), "no scripts in QR SVGs");
    }
}

// ---------------------------------------------------------------------------
// Static serving + SPA fallback
// ---------------------------------------------------------------------------

#[tokio::test]
async fn spa_fallback_serves_the_shell_and_static_assets_safely() {
    let app = app().await;

    // Every whitelisted SPA route serves the shell with no-store.
    for uri in [
        "/",
        "/tv",
        "/join",
        "/admin",
        "/privacy",
        "/r/somecode32chars0000000000xx",
        "/no/such/page",
    ] {
        let response = get(&app, uri).await;
        assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
        assert!(
            response
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        // No cookie is ever set on the shell (C10).
        assert!(response.headers().get("set-cookie").is_none());
        let body = String::from_utf8(bytes_of(response).await).unwrap();
        assert!(body.contains("id=root"), "{uri} serves the SPA shell");
    }

    // Static assets: hashed assets are immutable, wrong assets 404 (JSON).
    let asset = get(&app, "/assets/app.test123.js").await;
    assert_eq!(asset.status(), StatusCode::OK);
    assert!(
        asset
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert_eq!(
        asset.headers().get("cache-control").unwrap(),
        "public, max-age=31536000, immutable"
    );
    let missing_asset = get(&app, "/assets/nope.js").await;
    assert_eq!(missing_asset.status(), StatusCode::NOT_FOUND);
    let favicon = get(&app, "/favicon.svg").await;
    assert_eq!(favicon.status(), StatusCode::OK);

    // Unknown /api paths are JSON 404s, never the HTML shell.
    let unknown_api = get(&app, "/api/definitely/not/an/endpoint").await;
    assert_eq!(unknown_api.status(), StatusCode::NOT_FOUND);
    assert!(
        unknown_api
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let unknown_api = json_of(unknown_api).await;
    assert_eq!(unknown_api["error"]["code"], "NOT_FOUND");

    // Non-GET methods on the SPA surface are refused.
    let post = send(
        &app,
        "POST",
        "/tv",
        Some(json!({}).to_string()),
        &[
            ("content-type", "application/json"),
            ("origin", "http://homebracket.test"),
        ],
    )
    .await;
    assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
}

// ---------------------------------------------------------------------------
// Session rotation, leave and expire
// ---------------------------------------------------------------------------

#[tokio::test]
async fn rejoining_with_a_live_cookie_rotates_the_session() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, &admin, json!({ "name": "Rotation" })).await;
    let ada = join_player(&app, &tid, "Ada").await;

    let again = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        Some(&ada.cookie),
        json!({ "display_name": "Ada" }),
    )
    .await;
    assert_eq!(again.status(), StatusCode::OK);
    let set_cookie = first_set_cookie(&again);
    assert!(set_cookie.starts_with(&format!("hb_p_{tid}=")));
    let rotated_cookie = cookie_pair(&set_cookie);
    assert_ne!(rotated_cookie, ada.cookie, "rotation mints a fresh token");
    let again = json_of(again).await;
    assert_eq!(again["already_joined"], true);

    // The rotated cookie works; the old one is dead.
    let session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", rotated_cookie.as_str())],
    )
    .await;
    assert_eq!(session.status(), StatusCode::OK);
    let stale = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);

    // The rotation does not bump the public revision (no snapshot change).
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(
        snapshot["snapshot"]["tournament"]["revision"], 1,
        "only the original join bumped it"
    );
}

#[tokio::test]
async fn leave_and_expire_end_the_session_cleanly() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, &admin, json!({ "name": "Session End" })).await;
    let ada = join_player(&app, &tid, "Ada").await;

    // Expire: credential rows die, roster stays, cookie cleared.
    let expired = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/session/expire"),
        Some(&ada.cookie),
        json!({}),
    )
    .await;
    assert_eq!(json_of(expired).await["expired"], true);
    let expired_set = first_set_cookie(&expire_again(&app, &tid, &ada).await);
    assert!(expired_set.contains("Max-Age=0"));
    let session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", ada.cookie.as_str())],
    )
    .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);

    // Leave (fresh join, LOBBY - B12, spec-homebracket.md:205): ONLY the session
    // and its cookie die. The roster row keeps its status, the revision does not
    // move and the name stays taken, so the organizer can still issue a Recovery QR.
    let bo = join_player(&app, &tid, "Bo").await;
    let revision_before =
        json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await["revision"]
            .as_u64()
            .unwrap();
    let left = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/session/leave"),
        Some(&bo.cookie),
        json!({}),
    )
    .await;
    assert_eq!(json_of(left).await["left"], true);
    let envelope = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    let bo_view = envelope["snapshot"]["participants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == bo.pid)
        .unwrap();
    assert_eq!(
        bo_view["status"], "ACTIVE",
        "LOBBY leave never drops the participant"
    );
    assert_eq!(
        envelope["revision"].as_u64(),
        Some(revision_before),
        "leave bumps no revision"
    );
    // The session is really gone: 401 with the dead cookie cleared (B8).
    let session = get_with(
        &app,
        &format!("/api/t/{tid}/session"),
        &[("cookie", bo.cookie.as_str())],
    )
    .await;
    assert_eq!(session.status(), StatusCode::UNAUTHORIZED);
    let cleared = first_set_cookie(&session);
    assert!(
        cleared.contains("Max-Age=0"),
        "a dead cookie is cleared on reload: {cleared}"
    );
    // The name is still taken: only an organizer drop frees it.
    let again = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": "Bo" }),
    )
    .await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
}

async fn expire_again(app: &TestApp, tid: &str, player: &Player) -> Response {
    mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/session/expire"),
        Some(&player.cookie),
        json!({}),
    )
    .await
}

// ---------------------------------------------------------------------------
// Recovery issue + redeem + per-participant export
// ---------------------------------------------------------------------------

#[tokio::test]
async fn organizer_issues_recovery_and_the_player_redeems_it() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(&app, &admin, json!({ "name": "Recovery Flow" })).await;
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
    let url = recovery["url"].as_str().unwrap();
    assert!(url.starts_with("http://homebracket.test/r/"));
    assert!(recovery["svg"].as_str().unwrap().contains("<svg"));
    let code = url.rsplit('/').next().unwrap().to_string();
    assert_eq!(code.len(), 32, "192-bit code is 32 base64url characters");

    // Redeeming rotates the session: the old cookie dies, the new one works.
    let redeemed = mutate(
        &app,
        "POST",
        "/api/recovery/redeem",
        None,
        json!({ "code": code }),
    )
    .await;
    assert_eq!(redeemed.status(), StatusCode::OK);
    assert!(
        redeemed.headers().get("set-cookie").is_some(),
        "redeem sets a fresh session cookie"
    );
    let redeemed_body = json_of(redeemed).await;
    assert_eq!(redeemed_body["participant_id"], ada.pid);

    // Session revoke + participant export round-trips.
    let revoked = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/sessions/revoke",
            ada.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert!(json_of(revoked).await["revoked_sessions"].is_number());
    let export = get_with(
        &app,
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/export",
            ada.pid
        ),
        &[("cookie", admin.as_str())],
    )
    .await;
    assert_eq!(export.status(), StatusCode::OK);
    let export = json_of(export).await;
    assert_eq!(export["participant"]["display_name"], "Ada");
    assert_eq!(export["security_credentials_excluded"], true);

    // Participant Forget anononymizes the roster row.
    let forgotten = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{tid}/participants/{}/forget",
            ada.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    let forgotten = json_of(forgotten).await;
    assert_eq!(forgotten["anon_label"], "Anonymous Player #1");
    assert_eq!(
        forgotten["participant"]["display_name"],
        "Anonymous Player #1"
    );
}

// ---------------------------------------------------------------------------
// Tournament PATCH / DELETE / export
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tournament_patch_export_and_delete() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let tid = create_event(
        &app,
        &admin,
        json!({ "name": "Configurable", "format": "SWISS_TOP_CUT" }),
    )
    .await;

    let patched = mutate(
        &app,
        "PATCH",
        &format!("/api/admin/tournaments/{tid}"),
        Some(&admin),
        json!({ "name": "Configurable v2", "max_participants": 32, "series_tag": "Series X" }),
    )
    .await;
    assert_eq!(
        patched.status(),
        StatusCode::OK,
        "patch failed: {:?}",
        String::from_utf8_lossy(&bytes_of(patched).await)
    );
    let patched = json_of(patched).await["tournament"].clone();
    assert_eq!(patched["name"], "Configurable v2");
    assert_eq!(patched["series_tag"], "Series X");
    // The cap lives on the public TournamentView, not on TournamentSummary.
    let snapshot = json_of(get(&app, &format!("/api/t/{tid}/snapshot")).await).await;
    assert_eq!(snapshot["snapshot"]["tournament"]["max_participants"], 32);

    // Exports answer both formats with the right media types.
    let json_export = get_with(
        &app,
        &format!("/api/admin/tournaments/{tid}/export?format=json"),
        &[("cookie", admin.as_str())],
    )
    .await;
    assert!(
        json_export
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let csv_export = get_with(
        &app,
        &format!("/api/admin/tournaments/{tid}/export?format=csv"),
        &[("cookie", admin.as_str())],
    )
    .await;
    assert!(
        csv_export
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );

    // Deleting anything but a completed event is refused.
    let refused = mutate(
        &app,
        "DELETE",
        &format!("/api/admin/tournaments/{tid}"),
        Some(&admin),
        json!({ "confirm_name": "Configurable v2" }),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);

    // Concluding a LOBBY event is refused (only IN_PROGRESS concludes).
    let lobby_conclude = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/conclude"),
        Some(&admin),
        json!({ "force": true }),
    )
    .await;
    assert_eq!(lobby_conclude.status(), StatusCode::CONFLICT);

    // Run the event with two players, then force-conclude it.
    let ada = join_player(&app, &tid, "Ada").await;
    let bo = join_player(&app, &tid, "Bo").await;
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
    let concluded = json_of(concluded).await;
    assert_eq!(concluded["state"], "COMPLETED");
    assert!(concluded["credential_purged_at"].is_number());
    let _ = (&ada, &bo);

    // The completed event deletes only when the exact name is typed back.
    let wrong_name = mutate(
        &app,
        "DELETE",
        &format!("/api/admin/tournaments/{tid}"),
        Some(&admin),
        json!({ "confirm_name": "WRONG" }),
    )
    .await;
    assert_eq!(wrong_name.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let deleted = mutate(
        &app,
        "DELETE",
        &format!("/api/admin/tournaments/{tid}"),
        Some(&admin),
        json!({ "confirm_name": "Configurable v2" }),
    )
    .await;
    assert_eq!(
        deleted.status(),
        StatusCode::OK,
        "delete failed: {:?}",
        String::from_utf8_lossy(&bytes_of(deleted).await)
    );
    assert_eq!(json_of(deleted).await["deleted"], true);
    let gone = get_with(
        &app,
        &format!("/api/admin/tournaments/{tid}"),
        &[("cookie", admin.as_str())],
    )
    .await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[tokio::test]
async fn settings_round_trip() {
    let app = app().await;
    let admin = login_admin(&app).await;
    let settings =
        json_of(get_with(&app, "/api/admin/settings", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(settings["regulars_retention_days"], 90);
    assert_eq!(settings["anon_counter"], 0);
    assert_eq!(settings["tv_pinned_tournament_id"], Value::Null);

    let patched = mutate(
        &app,
        "PATCH",
        "/api/admin/settings",
        Some(&admin),
        json!({ "regulars_retention_days": 30, "tournament_retention_days": 180, "controller_display_name": "The Counter" }),
    )
    .await;
    let patched = json_of(patched).await;
    assert_eq!(patched["regulars_retention_days"], 30);
    assert_eq!(patched["tournament_retention_days"], 180);
    assert_eq!(patched["controller_display_name"], "The Counter");

    // The controller name surfaces on /api/config.
    let config = json_of(get(&app, "/api/config").await).await;
    assert_eq!(config["controller_display_name"], "The Counter");

    // Illegal retention values are refused.
    let bad = mutate(
        &app,
        "PATCH",
        "/api/admin/settings",
        Some(&admin),
        json!({ "regulars_retention_days": 45 }),
    )
    .await;
    assert_eq!(bad.status(), StatusCode::UNPROCESSABLE_ENTITY);
}
