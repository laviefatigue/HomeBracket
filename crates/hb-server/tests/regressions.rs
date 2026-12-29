//! Route-level regressions for the M1 audit blockers: B5 (cancel-submit guard
//! order, no spurious SSE), B6 (Forget linkage + SSE on every affected event),
//! B7 (counter check-in honours record_attendance in one transaction), B13
//! (clone route + tables_count), B14 (transactional expected_revision), B15
//! (retention settings + sweep on the Regulars tab) and B17 (embedded shell).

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

const ORIGIN: &str = "http://homebracket.test";
const INDEX_HTML: &str = "<!doctype html><html><body><div id=root>SHELL</div></body></html>";

struct TestApp {
    router: Router,
    state: Arc<AppState>,
    _dir: tempfile::TempDir,
}

async fn app() -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("index.html"), INDEX_HTML).unwrap();
    let store = Store::open_in_memory().unwrap();
    store.set_admin_passcode("organizer-passcode-1").unwrap();
    let config = Config {
        bind_addr: "127.0.0.1:8127".parse().unwrap(),
        demo_mode: false,
        db_explicit: true,
        db_path: dir.path().join("hb.db"),
        web_dist: Some(dist),
        public_url: Some(ORIGIN.into()),
        admin_passcode: None,
        cookie_secure_override: None,
        trust_forwarded_proto: false,
        login_backoff_base_ms: 40,
        login_backoff_max_ms: 160,
        sse_ping_interval_ms: 60,
        sse_global_max: 256,
        sse_per_tournament_max: 128,
        sse_per_session_max: 2,
    };
    let state = AppState::new(Arc::new(store), config);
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

async fn mutate(
    app: &TestApp,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Value,
) -> Response {
    let mut headers: Vec<(&str, &str)> =
        vec![("content-type", "application/json"), ("origin", ORIGIN)];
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
        .expect("Set-Cookie")
        .to_str()
        .unwrap()
        .to_string()
}

/// Same as [admin], callable from a test that already bound a local named `admin`.
async fn login(app: &TestApp) -> String {
    admin(app).await
}

async fn admin(app: &TestApp) -> String {
    let response = mutate(
        app,
        "POST",
        "/api/admin/session",
        None,
        json!({ "passcode": "organizer-passcode-1" }),
    )
    .await;
    cookie_pair(&first_set_cookie(&response))
}

async fn event(app: &TestApp, admin: &str, body: Value) -> String {
    let response = mutate(app, "POST", "/api/admin/tournaments", Some(admin), body).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "create: {:?}",
        json_of(response).await
    );
    json_of(response).await["tournament"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[derive(Clone)]
struct Player {
    cookie: String,
    pid: String,
}

async fn join(app: &TestApp, tid: &str, name: &str) -> Player {
    let response = mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/join"),
        None,
        json!({ "display_name": name }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let cookie = cookie_pair(&first_set_cookie(&response));
    let pid = json_of(response).await["participant"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    Player { cookie, pid }
}

async fn snapshot(app: &TestApp, tid: &str) -> Value {
    json_of(get_with(app, &format!("/api/t/{tid}/snapshot"), &[]).await).await
}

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

/// Four players, two-round Swiss, started: two OPEN matches in round 1.
async fn started_four(app: &TestApp) -> (String, String, Vec<Player>) {
    let admin = admin(app).await;
    let tid = event(
        app,
        &admin,
        json!({ "name": "Regression Four", "round_count": 2 }),
    )
    .await;
    let players = vec![
        join(app, &tid, "Alpha").await,
        join(app, &tid, "Beta").await,
        join(app, &tid, "Gamma").await,
        join(app, &tid, "Delta").await,
    ];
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

async fn open_matches(app: &TestApp, tid: &str) -> Vec<Value> {
    let snap = snapshot(app, tid).await;
    snap["snapshot"]["rounds"][0]["matches"]
        .as_array()
        .unwrap()
        .clone()
}

async fn report(app: &TestApp, tid: &str, mid: &str, player: &Player, outcome: &str) -> Response {
    mutate(
        app,
        "POST",
        &format!("/api/t/{tid}/matches/{mid}/report"),
        Some(&player.cookie),
        json!({ "outcome": outcome }),
    )
    .await
}

// ---------------------------------------------------------------------------
// B5 - cancel-submit: seated first, idempotent no-op publishes no revision
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b5_cancel_submit_checks_the_seat_first_and_never_publishes_a_spurious_revision() {
    let app = app().await;
    let (admin, tid, players) = started_four(&app).await;
    let matches = open_matches(&app, &tid).await;
    let (m0, m1) = (
        matches[0]["id"].as_str().unwrap().to_string(),
        matches[1]["id"].as_str().unwrap().to_string(),
    );
    let seats = |m: &Value| {
        m["seats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["participant_id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (s0, s1) = (seats(&matches[0]), seats(&matches[1]));
    let by_pid = |pid: &str| players.iter().find(|p| p.pid == pid).cloned().unwrap();
    let (outsider, voter, bystander) = (by_pid(&s0[0]), by_pid(&s1[0]), by_pid(&s1[1]));
    // Match 1 is OPEN. A player seated in match 0 tries to cancel match 1: the seat
    // guard comes BEFORE the status answer -> 403 NOT_SEATED, not 409.
    let wrong_seat = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m1}/cancel-submit"),
        Some(&outsider.cookie),
        json!({}),
    )
    .await;
    assert_eq!(wrong_seat.status(), StatusCode::FORBIDDEN);
    assert_eq!(json_of(wrong_seat).await["error"]["code"], "NOT_SEATED");
    // A seated player cancels their OWN match while it is OPEN (nothing to cancel): 409.
    let open = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m1}/cancel-submit"),
        Some(&bystander.cookie),
        json!({}),
    )
    .await;
    assert_eq!(open.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(open).await["error"]["code"], "MATCH_NOT_REPORTABLE");
    // A vote lands on match 1 -> PENDING_CONFIRM.
    let vote = report(&app, &tid, &m1, &voter, "WIN").await;
    assert_eq!(vote.status(), StatusCode::OK);
    let revision_before = snapshot(&app, &tid).await["revision"].as_u64().unwrap();
    // Open a stream, then let the bystander (no vote) cancel: 200, revision unchanged,
    // and NO revision frame is published for the no-op.
    let stream_response = get_with(&app, &format!("/api/t/{tid}/events"), &[]).await;
    let mut stream = stream_response.into_body().into_data_stream();
    frames(&mut stream, std::time::Duration::from_millis(150)).await;
    let noop = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m1}/cancel-submit"),
        Some(&bystander.cookie),
        json!({}),
    )
    .await;
    assert_eq!(
        noop.status(),
        StatusCode::OK,
        "idempotent retry for a caller without a vote"
    );
    let body = json_of(noop).await;
    assert_eq!(
        body["match"]["status"], "PENDING_CONFIRM",
        "the pending vote stays"
    );
    assert_eq!(
        snapshot(&app, &tid).await["revision"].as_u64(),
        Some(revision_before),
        "no write"
    );
    let quiet = frames(&mut stream, std::time::Duration::from_millis(250)).await;
    assert!(
        !quiet.iter().any(|f| event_name(f) == "revision"),
        "B5: no spurious SSE for a no-op: {quiet:?}"
    );
    // The voter cancels their own vote: the row is deleted, the match reopens, revision +1, SSE published.
    let own = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m1}/cancel-submit"),
        Some(&voter.cookie),
        json!({}),
    )
    .await;
    assert_eq!(own.status(), StatusCode::OK);
    let body = json_of(own).await;
    assert_eq!(body["match"]["status"], "OPEN");
    assert_eq!(body["match"]["submission_count"], 0);
    assert_eq!(body["revision"].as_u64(), Some(revision_before + 1));
    let live = frames(&mut stream, std::time::Duration::from_millis(300)).await;
    assert!(
        live.iter().any(|f| event_name(f) == "revision"),
        "a real cancel publishes a revision"
    );
    let _ = (admin, m0);
}

// ---------------------------------------------------------------------------
// B6 - Forget anonymizes linked rosters everywhere and publishes each event
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b6_forget_anonymizes_every_linked_roster_and_publishes_each_event() {
    let app = app().await;
    let admin = admin(&app).await;
    let (t1, t2) = (
        event(&app, &admin, json!({ "name": "One" })).await,
        event(&app, &admin, json!({ "name": "Two" })).await,
    );
    let ada1 = join(&app, &t1, "Ada").await;
    let ada2 = join(&app, &t2, "Ada").await;
    let bo1 = join(&app, &t1, "Bo").await;
    // Tally Ada in event one (links ada1 by participant id) and record a manual
    // attendance for "Ada" in event two without a participant id: the store links
    // the ACTIVE participant of that event by name_key (ada2).
    let tally = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{t1}/regulars/tally"),
        Some(&admin),
        json!({ "participant_ids": [ada1.pid, bo1.pid] }),
    )
    .await;
    assert_eq!(tally.status(), StatusCode::OK);
    let manual = mutate(
        &app,
        "POST",
        "/api/admin/regulars/attendance",
        Some(&admin),
        json!({ "display_alias": "Ada", "tournament_id": t2 }),
    )
    .await;
    assert_eq!(manual.status(), StatusCode::OK);
    // Streams on BOTH events: the alias forget must publish a revision to each.
    let s1 = get_with(&app, &format!("/api/t/{t1}/events"), &[])
        .await
        .into_body()
        .into_data_stream();
    let s2 = get_with(&app, &format!("/api/t/{t2}/events"), &[])
        .await
        .into_body()
        .into_data_stream();
    let (mut s1, mut s2) = (s1, s2);
    frames(&mut s1, std::time::Duration::from_millis(150)).await;
    frames(&mut s2, std::time::Duration::from_millis(150)).await;
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    let ada_alias = aliases["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["display_alias"] == "Ada")
        .expect("Ada alias")
        .clone();
    let rev1 = snapshot(&app, &t1).await["revision"].as_u64().unwrap();
    let rev2 = snapshot(&app, &t2).await["revision"].as_u64().unwrap();
    let forgotten = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/regulars/{}/forget",
            ada_alias["id"].as_str().unwrap()
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(forgotten.status(), StatusCode::OK);
    let body = json_of(forgotten).await;
    assert_eq!(
        body["participants_anonymized"], 2,
        "both linked Ada rows (one per event)"
    );
    assert_eq!(body["tournaments_affected"], 2);
    let label = body["anon_label"].as_str().unwrap().to_string();
    // Both rosters show the Anonymous label under one shared ordinal; Bo is untouched.
    for (tid, pid) in [(&t1, &ada1.pid), (&t2, &ada2.pid)] {
        let snap = snapshot(&app, tid).await;
        let row = snap["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == *pid)
            .unwrap();
        assert_eq!(row["display_name"], label);
    }
    let snap1 = snapshot(&app, &t1).await;
    assert_eq!(
        snap1["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == bo1.pid)
            .unwrap()["display_name"],
        "Bo"
    );
    assert!(snap1["revision"].as_u64() > Some(rev1));
    assert!(
        snapshot(&app, &t2).await["revision"].as_u64() > Some(rev2),
        "B6: every affected event's revision bumps"
    );
    for stream in [&mut s1, &mut s2] {
        let live = frames(stream, std::time::Duration::from_millis(300)).await;
        assert!(
            live.iter().any(|f| event_name(f) == "revision"),
            "B6: a revision is broadcast on every affected event"
        );
    }
    // The participant-level forget anonymizes Bo AND his linked alias, and publishes.
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert!(
        aliases["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["display_alias"] == "Bo"),
        "Bo's alias still carries his name"
    );
    let rev = snapshot(&app, &t1).await["revision"].as_u64().unwrap();
    let forget_bo = mutate(
        &app,
        "POST",
        &format!(
            "/api/admin/tournaments/{t1}/participants/{}/forget",
            bo1.pid
        ),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(forget_bo.status(), StatusCode::OK);
    let body = json_of(forget_bo).await;
    assert_eq!(
        body["participant"]["display_name"],
        body["anon_label"].as_str().unwrap()
    );
    assert!(body["revision"].as_u64() > Some(rev));
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert!(
        !aliases["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["display_alias"] == "Bo"),
        "B6: the linked alias is anonymized too"
    );
    let live = frames(&mut s1, std::time::Duration::from_millis(300)).await;
    assert!(live.iter().any(|f| event_name(f) == "revision"));
}

// ---------------------------------------------------------------------------
// B7 - counter check-in honours record_attendance inside ONE transaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b7_counter_checkin_record_attendance_false_touches_no_regulars_rows() {
    let app = app().await;
    let admin = admin(&app).await;
    let tid = event(&app, &admin, json!({ "name": "Counter" })).await;
    // record_attendance=false: the player joins the roster and gets a pass, but no
    // alias and no attendance row exist.
    let quiet = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/counter-checkin"),
        Some(&admin),
        json!({ "display_name": "Quiet Quinn", "record_attendance": false }),
    )
    .await;
    assert_eq!(quiet.status(), StatusCode::OK, "{:?}", json_of(quiet).await);
    let body = json_of(quiet).await;
    assert_eq!(body["attendance_recorded"], false);
    assert_eq!(
        body["participant"]["status"], "ACTIVE",
        "B1: ACTIVE immediately"
    );
    assert!(
        body["recovery"]["url"]
            .as_str()
            .unwrap()
            .ends_with("/r/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
            || body["recovery"]["url"].as_str().unwrap().contains("/r/")
    );
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(
        aliases["aliases"].as_array().unwrap().len(),
        0,
        "no regulars row was written"
    );
    assert_eq!(
        snapshot(&app, &tid).await["snapshot"]["participants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // record_attendance=true: the alias appears, linked, and the counter tally audits.
    let loud = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/counter-checkin"),
        Some(&admin),
        json!({ "display_name": "Loud Larry", "record_attendance": true }),
    )
    .await;
    assert_eq!(loud.status(), StatusCode::OK);
    assert_eq!(json_of(loud).await["attendance_recorded"], true);
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    let names: Vec<&str> = aliases["aliases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["display_alias"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["Loud Larry"]);
    // Atomicity: a refused check-in (name taken) leaves NO alias behind.
    let taken = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/counter-checkin"),
        Some(&admin),
        json!({ "display_name": "Loud Larry", "record_attendance": true }),
    )
    .await;
    assert_eq!(
        taken.status(),
        StatusCode::OK,
        "the alias is linked: the pass is re-minted for the same participant"
    );
    let event_with_taken = event(&app, &admin, json!({ "name": "Taken" })).await;
    let _ada = join(&app, &event_with_taken, "Vera Veto").await;
    let refused = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{event_with_taken}/counter-checkin"),
        Some(&admin),
        json!({ "display_name": "vera veto", "record_attendance": true }),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT, "NAME_TAKEN");
    let aliases =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert!(
        !aliases["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["display_alias"].to_string().to_lowercase() == "vera veto"),
        "B7: the refused check-in rolled back with zero orphan rows"
    );
    let audit = json_of(
        get_with(
            &app,
            &format!("/api/admin/tournaments/{event_with_taken}/audit"),
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    assert!(
        !audit["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "REGULAR_TALLY_RECORDED"),
        "no tally audit for the refused check-in"
    );
}

// ---------------------------------------------------------------------------
// B13 - tables_count on create + the Run Again clone route
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b13_create_accepts_tables_count_and_the_clone_route_runs_again() {
    let app = app().await;
    let admin = admin(&app).await;
    let created = mutate(&app, "POST", "/api/admin/tournaments", Some(&admin), json!({ "name": "Tables", "format": "SWISS_TOP_CUT", "round_count": 16, "top_cut_size": 8, "tables_count": 7, "max_participants": 32, "series_tag": "Dice" })).await;
    assert_eq!(
        created.status(),
        StatusCode::OK,
        "round_count 16 is legal (B13)"
    );
    let source = json_of(created).await["tournament"].clone();
    assert_eq!(source["tables_count"], 7);
    assert_eq!(source["round_count"], 16);
    let tid = source["id"].as_str().unwrap().to_string();
    let _p = join(&app, &tid, "Alpha").await;
    let _q = join(&app, &tid, "Beta").await;
    let started = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/start"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);
    // A round_count of 17 is refused by validation.
    let too_many = mutate(
        &app,
        "POST",
        "/api/admin/tournaments",
        Some(&admin),
        json!({ "name": "Too Many", "round_count": 17 }),
    )
    .await;
    assert_eq!(too_many.status(), StatusCode::UNPROCESSABLE_ENTITY);
    // POST /api/admin/tournaments/:id/clone -> a fresh LOBBY event with the settings.
    let revision_before = json_of(
        get_with(
            &app,
            "/api/admin/tournaments",
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await["tournaments"]
        .as_array()
        .unwrap()
        .len();
    let cloned = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/clone"),
        Some(&admin),
        json!({}),
    )
    .await;
    assert_eq!(cloned.status(), StatusCode::OK);
    let clone = json_of(cloned).await["tournament"].clone();
    assert_ne!(clone["id"], source["id"]);
    assert_eq!(clone["state"], "LOBBY");
    assert_eq!(clone["revision"], 0);
    for key in [
        "name",
        "series_tag",
        "format",
        "round_count",
        "top_cut_size",
        "tables_count",
        "preset_id",
    ] {
        assert_eq!(clone[key], source[key], "{key} carries over");
    }
    assert_eq!(clone["participant_count"], 0, "empty roster");
    let list = json_of(
        get_with(
            &app,
            "/api/admin/tournaments",
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(
        list["tournaments"].as_array().unwrap().len(),
        revision_before + 1
    );
    let audit = json_of(
        get_with(
            &app,
            &format!(
                "/api/admin/tournaments/{}/audit",
                clone["id"].as_str().unwrap()
            ),
            &[("cookie", admin.as_str())],
        )
        .await,
    )
    .await;
    assert_eq!(audit["events"][0]["action"], "RUN_AGAIN");
    assert_eq!(
        audit["events"][0]["detail"]["source_tournament_id"],
        source["id"]
    );
    // Unauthenticated clone is refused.
    let anon = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/clone"),
        None,
        json!({}),
    )
    .await;
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
}

// ---------------------------------------------------------------------------
// B14 - expected_revision is enforced inside the store transaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b14_stale_expected_revision_is_a_409_and_writes_nothing() {
    let app = app().await;
    let (admin, tid, players) = started_four(&app).await;
    let matches = open_matches(&app, &tid).await;
    let m0 = matches[0]["id"].as_str().unwrap().to_string();
    let s0: Vec<String> = matches[0]["seats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["participant_id"].as_str().unwrap().to_string())
        .collect();
    let (reporter, winner) = (
        players.iter().find(|p| p.pid == s0[0]).unwrap(),
        players.iter().find(|p| p.pid == s0[1]).unwrap(),
    );
    let current = snapshot(&app, &tid).await["revision"].as_u64().unwrap();
    // A client that saw an older revision is refused with 409 STALE_REVISION.
    let stale = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m0}/report"),
        Some(&reporter.cookie),
        json!({ "outcome": "WIN", "expected_revision": current + 5 }),
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let body = json_of(stale).await;
    assert_eq!(body["error"]["code"], "STALE_REVISION");
    assert_eq!(body["error"]["details"]["revision"], current);
    assert_eq!(
        snapshot(&app, &tid).await["revision"].as_u64(),
        Some(current),
        "nothing written"
    );
    // The matching revision goes through.
    let ok = mutate(
        &app,
        "POST",
        &format!("/api/t/{tid}/matches/{m0}/report"),
        Some(&reporter.cookie),
        json!({ "outcome": "WIN", "expected_revision": current }),
    )
    .await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(json_of(ok).await["revision"].as_u64(), Some(current + 1));
    // Organizer resolve carries the same guard.
    let current = current + 1;
    let stale_resolve = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/matches/{m0}/resolve"),
        Some(&admin),
        json!({ "winner_id": winner.pid, "reason": "ruling", "expected_revision": current - 1 }),
    )
    .await;
    assert_eq!(stale_resolve.status(), StatusCode::CONFLICT);
    assert_eq!(
        json_of(stale_resolve).await["error"]["code"],
        "STALE_REVISION"
    );
    let resolved = mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/matches/{m0}/resolve"),
        Some(&admin),
        json!({ "winner_id": winner.pid, "reason": "ruling", "expected_revision": current }),
    )
    .await;
    assert_eq!(resolved.status(), StatusCode::OK);
    assert_eq!(
        json_of(resolved).await["match"]["resolved_by"],
        "ADMIN_OVERRIDE"
    );
}

// ---------------------------------------------------------------------------
// B15 - tournament_retention_days 30..=3650; the Regulars tab runs the sweep
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b15_settings_accept_tournament_retention_30_to_3650_and_the_regulars_tab_sweeps() {
    let app = app().await;
    let admin = admin(&app).await;
    for bad in [29u32, 3651, 7, 0] {
        let refused = mutate(
            &app,
            "PATCH",
            "/api/admin/settings",
            Some(&admin),
            json!({ "tournament_retention_days": bad }),
        )
        .await;
        assert_eq!(
            refused.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad} days must be refused"
        );
        assert_eq!(json_of(refused).await["error"]["code"], "VALIDATION_FAILED");
    }
    for good in [30u32, 365, 3650] {
        let ok = mutate(
            &app,
            "PATCH",
            "/api/admin/settings",
            Some(&admin),
            json!({ "tournament_retention_days": good }),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(json_of(ok).await["tournament_retention_days"], good);
    }
    let settings =
        json_of(get_with(&app, "/api/admin/settings", &[("cookie", admin.as_str())]).await).await;
    assert_eq!(settings["regulars_retention_days"], 90);
    assert_eq!(settings["tournament_retention_days"], 3650);
    // Opening the Regulars tab sweeps: an alias past its 7-day window comes back
    // anonymized on the very first list after the window elapsed.
    mutate(
        &app,
        "PATCH",
        "/api/admin/settings",
        Some(&admin),
        json!({ "regulars_retention_days": 7 }),
    )
    .await;
    let tid = event(&app, &admin, json!({ "name": "Sweep" })).await;
    let fading = join(&app, &tid, "Fading Fast").await;
    mutate(
        &app,
        "POST",
        &format!("/api/admin/tournaments/{tid}/regulars/tally"),
        Some(&admin),
        json!({ "participant_ids": [fading.pid] }),
    )
    .await;
    let before =
        json_of(get_with(&app, "/api/admin/regulars", &[("cookie", admin.as_str())]).await).await;
    assert!(
        before["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["display_alias"] == "Fading Fast")
    );
    // Eight days later the organizer signs in again (the 12 h cookie has lapsed) and
    // opens the Regulars tab: the sweep runs and the alias comes back anonymized.
    let now = app.state.store.now_ms();
    app.state
        .store
        .set_clock(Box::new(move || now + 8 * 86_400_000));
    let admin_late = login(&app).await;
    let after = json_of(
        get_with(
            &app,
            "/api/admin/regulars",
            &[("cookie", admin_late.as_str())],
        )
        .await,
    )
    .await;
    assert!(
        after["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["display_alias"] != "Fading Fast"),
        "B15: swept on list"
    );
    assert!(
        after["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["anonymized_at"].is_number())
    );
}

// ---------------------------------------------------------------------------
// B17 - the embedded shell is served when no disk root is configured
// ---------------------------------------------------------------------------

#[tokio::test]
async fn b17_embedded_shell_is_served_without_a_disk_root() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let config = Config {
        bind_addr: "127.0.0.1:8127".parse().unwrap(),
        demo_mode: false,
        db_explicit: true,
        db_path: dir.path().join("hb.db"),
        web_dist: None,
        public_url: None,
        admin_passcode: None,
        cookie_secure_override: None,
        trust_forwarded_proto: false,
        login_backoff_base_ms: 40,
        login_backoff_max_ms: 160,
        sse_ping_interval_ms: 60,
        sse_global_max: 256,
        sse_per_tournament_max: 128,
        sse_per_session_max: 2,
    };
    let state = AppState::new(Arc::new(store), config);
    let app = TestApp {
        router: hb_server::build_router(Arc::clone(&state)),
        state,
        _dir: dir,
    };
    let shell = get_with(&app, "/", &[]).await;
    assert_eq!(shell.status(), StatusCode::OK);
    assert_eq!(
        shell.headers().get("cache-control").unwrap(),
        "no-store",
        "the shell is never cached"
    );
    let body = String::from_utf8(bytes_of(shell).await).unwrap();
    if hb_server::embedded::is_available() {
        assert!(
            body.contains("<div id=\"root\"></div>") || body.contains("id=\"root\""),
            "the compiled-in web/dist shell is served: {} bytes",
            body.len()
        );
        assert!(hb_server::embedded::get("index.html").is_some());
        // A hashed asset is served immutable; a missing asset is a 404, never the shell.
        let asset = get_with(&app, "/assets/does-not-exist.js", &[]).await;
        assert_eq!(asset.status(), StatusCode::NOT_FOUND);
        let traversal = get_with(&app, "/assets/%2e%2e/index.html", &[]).await;
        assert_eq!(traversal.status(), StatusCode::NOT_FOUND);
    } else {
        assert!(
            body.contains("HomeBracket API is running"),
            "builtin shell when nothing is embedded"
        );
    }
    // SPA routes fall back to the shell; API misses stay JSON.
    let route = get_with(&app, "/t/01900000-0000-7000-8000-000000000001/join", &[]).await;
    assert_eq!(route.status(), StatusCode::OK);
    let api = get_with(&app, "/api/nope", &[]).await;
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    assert!(
        api.headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
}
