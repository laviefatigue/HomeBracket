use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use hb_core::domain::{Format, MatchStatus, RoundStage, RoundStatus, TournamentStatus};
use hb_server::{AppState, config::Config};
use hb_store::{CreateTournamentParams, Store, StoreError};
use std::sync::Arc;
use tower::ServiceExt;
fn config_for(demo: bool) -> Config {
    Config {
        bind_addr: "127.0.0.1:8123".parse().unwrap(),
        db_path: "demo.db".into(),
        demo_mode: demo,
        db_explicit: true,
        web_dist: None,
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
fn app(demo: bool) -> (Router, Arc<AppState>) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let cfg = config_for(demo);
    let state = AppState::new(store, cfg);
    if demo {
        hb_server::demo::seed_demo_store(&state.store, hb_server::demo::DEMO_PASSCODE).unwrap();
    }
    (hb_server::build_router(state.clone()), state)
}
async fn req(r: &Router, method: &str, path: &str, body: &str) -> axum::response::Response {
    r.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", "homebracket.test")
                .header("origin", "http://homebracket.test")
                .header("content-type", "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap()
}
#[tokio::test]
async fn production_has_no_demo_routes_and_keeps_headers() {
    let (r, _) = app(false);
    for p in [
        "/api/demo/unlock",
        "/api/demo/reset",
        "/api/demo/t/x/walk-in",
        "/api/demo/t/x/simulate-reports",
        "/api/demo/t/x/phone-session",
    ] {
        assert_eq!(
            req(&r, "POST", p, "{}").await.status(),
            StatusCode::NOT_FOUND
        );
    }
    let x = req(&r, "GET", "/api/config", "").await;
    assert!(x.headers().get("x-homebracket-demo").is_none());
    assert!(
        x.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    assert_eq!(x.headers()["x-frame-options"], "DENY");
}
#[tokio::test]
async fn demo_seed_and_headers_are_present() {
    let (r, s) = app(true);
    let x = req(&r, "GET", "/api/config", "").await;
    assert_eq!(x.headers()["x-homebracket-demo"], "1");
    assert!(
        x.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'self'")
    );
    assert_eq!(x.headers()["x-frame-options"], "SAMEORIGIN");
    let items = s.store.list_tournaments(None, None).unwrap();
    assert_eq!(items.len(), 4);
    for name in [
        "Friday Night Swiss",
        "Holiday Knockout",
        "Store Championship",
        "Summer Showdown",
    ] {
        assert!(items.iter().any(|x| x.name == name));
    }
}

#[tokio::test]
async fn demo_seeds_holiday_knockout_bracket() {
    let store = Store::open_in_memory().unwrap();
    let seed = hb_server::demo::seed_demo_store(&store, hb_server::demo::DEMO_PASSCODE).unwrap();

    // DemoSeedSummary serializes the fourth tournament id alongside the other three.
    let summary = serde_json::to_value(&seed).unwrap();
    for key in ["lobby_id", "live_id", "past_id", "knockout_id"] {
        assert!(
            summary[key].as_str().is_some(),
            "DemoSeedSummary JSON missing {key}: {summary}"
        );
    }
    assert_eq!(
        summary["knockout_id"].as_str(),
        Some(seed.knockout_id.as_str()),
        "DemoSeedSummary JSON knockout_id mismatch: {summary}"
    );

    let tour = store.get_tournament(&seed.knockout_id).unwrap();
    assert_eq!(tour.name, "Holiday Knockout");
    assert_eq!(tour.series_tag.as_deref(), Some("HOLIDAY"));
    assert_eq!(tour.format, Format::SingleElimination);
    assert_eq!(tour.state, TournamentStatus::InProgress);
    assert_eq!(tour.participant_count, 8);
    assert_eq!(tour.tables_count, Some(4));
    assert_eq!(
        tour.seed, 2025,
        "the deterministic knockout seed must be pinned"
    );

    let snap = store.get_snapshot(&tour.id, None).unwrap();
    assert_eq!(
        snap.participants
            .iter()
            .map(|p| p.display_name.as_str())
            .collect::<Vec<_>>(),
        vec!["Maya", "Sam", "Rin", "Diego", "Ada", "Kofi", "June", "Pax"],
        "8-player Holiday Knockout roster must preserve join/seed order"
    );
    assert_eq!(
        snap.rounds.len(),
        3,
        "an 8-player knockout pre-creates all 3 elimination rounds"
    );
    let (qf, sf, fin) = (&snap.rounds[0], &snap.rounds[1], &snap.rounds[2]);
    assert_eq!(
        (qf.number, sf.number, fin.number),
        (1, 2, 3),
        "rounds must be Quarterfinals, Semifinals, Final"
    );
    assert_eq!(
        (qf.matches.len(), sf.matches.len(), fin.matches.len()),
        (4, 2, 1)
    );
    assert_eq!(qf.stage, RoundStage::Elimination);
    assert_eq!(qf.status, RoundStatus::Active);
    assert_eq!(sf.status, RoundStatus::Scheduled);
    assert_eq!(fin.status, RoundStatus::Scheduled);

    let qf_statuses: Vec<MatchStatus> = qf.matches.iter().map(|m| m.status).collect();
    assert_eq!(
        qf_statuses,
        vec![
            MatchStatus::Confirmed,
            MatchStatus::PendingConfirm,
            MatchStatus::Confirmed,
            MatchStatus::Open
        ],
        "Quarterfinal states: {qf_statuses:?}"
    );
    assert_eq!(
        qf.matches
            .iter()
            .map(|m| m.submission_count)
            .collect::<Vec<_>>(),
        vec![2, 1, 2, 0],
        "Quarterfinal submission counts"
    );
    assert_eq!(
        qf.matches[3].table_number,
        Some(4),
        "the open QF match must be in play on table 4"
    );

    let pid = |name: &str| {
        snap.participants
            .iter()
            .find(|p| p.display_name == name)
            .unwrap()
            .id
            .clone()
    };
    assert_eq!(qf.matches[0].winner_id, Some(pid("Maya")));
    assert_eq!(qf.matches[1].winner_id, None);
    assert_eq!(qf.matches[2].winner_id, Some(pid("June")));
    assert_eq!(qf.matches[3].winner_id, None);

    assert_eq!(
        sf.matches[0].seats.len(),
        1,
        "SF 0 must hold exactly the QF 0 winner"
    );
    assert_eq!(sf.matches[0].seats[0].slot, 0);
    assert_eq!(sf.matches[0].seats[0].participant_id, pid("Maya"));
    assert_eq!(
        sf.matches[1].seats.len(),
        1,
        "SF 1 must hold exactly the QF 2 winner"
    );
    assert_eq!(sf.matches[1].seats[0].slot, 0);
    assert_eq!(sf.matches[1].seats[0].participant_id, pid("June"));
    assert_eq!(sf.matches[0].status, MatchStatus::Scheduled);
    assert_eq!(sf.matches[1].status, MatchStatus::Scheduled);
}

#[tokio::test]
async fn demo_unlock_walkin_phone_and_reset_work() {
    let (r, s) = app(true);
    let u = req(&r, "POST", "/api/demo/unlock", "{}").await;
    assert_eq!(u.status(), StatusCode::OK);
    let cookie = u.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(cookie.starts_with("hb_admin="));
    let seed = s.store.list_tournaments(None, None).unwrap();
    let lobby = seed
        .iter()
        .find(|x| x.name == "Friday Night Swiss")
        .unwrap();
    let walk = req(
        &r,
        "POST",
        &format!("/api/demo/t/{}/walk-in", lobby.id),
        "{}",
    )
    .await;
    assert_eq!(walk.status(), StatusCode::OK);
    assert_eq!(
        s.store
            .get_snapshot(&lobby.id, None)
            .unwrap()
            .participants
            .len(),
        6
    );
    let pid = s.store.get_snapshot(&lobby.id, None).unwrap().participants[0]
        .id
        .clone();
    let phone = req(
        &r,
        "POST",
        &format!("/api/demo/t/{}/phone-session", lobby.id),
        &format!("{{\"participant_id\":\"{pid}\"}}"),
    )
    .await;
    assert!(
        phone.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .starts_with(&format!("hb_p_{}=", lobby.id))
    );
    let clear = req(
        &r,
        "POST",
        &format!("/api/demo/t/{}/phone-session", lobby.id),
        "{\"participant_id\":null}",
    )
    .await;
    assert!(
        clear.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let reset = req(&r, "POST", "/api/demo/reset", "{}").await;
    assert_eq!(
        reset.status(),
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(
            &axum::body::to_bytes(reset.into_body(), usize::MAX)
                .await
                .unwrap()
        )
    );
    assert_eq!(s.store.list_tournaments(None, None).unwrap().len(), 4);
}
#[tokio::test]
async fn demo_mutations_are_csrf_protected() {
    let (r, _) = app(true);
    let x = r
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/demo/reset")
                .header("host", "homebracket.test")
                .header("origin", "https://evil.test")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(x.status(), StatusCode::FORBIDDEN);
}

/// Blocker 1 regression: Demo Mode must NEVER open, create or modify the
/// configured on-disk database, even when a production DB path is explicitly
/// set (as the Docker image does with HB_DB_PATH=/data/homebracket.db).
#[tokio::test]
async fn demo_startup_and_reset_never_touch_configured_disk_db() {
    let dir = tempfile::tempdir().unwrap();
    let disk_db = dir.path().join("production-homebracket.db");

    // A real production database with real tournament + participant data.
    let real = Store::open(&disk_db).unwrap();
    let real_t = real
        .create_tournament(CreateTournamentParams {
            name: "Real Shop FNM".into(),
            series_tag: Some("FNM".into()),
            format: Some(Format::SwissTopCut),
            round_count: Some(3),
            top_cut_size: Some(4),
            tables_count: Some(8),
            max_participants: None,
            preset_id: None,
            pin_to_tv: false,
        })
        .unwrap();
    real.join_tournament(&real_t.id, "Alice").unwrap();
    drop(real);

    // Same config shape the Docker image produces: demo_mode + explicit disk DB.
    let mut cfg = config_for(true);
    cfg.db_path = disk_db.clone();
    cfg.db_explicit = true;

    // Startup uses open_store_for_config (never Store::open on the disk path).
    let demo_store = Arc::new(hb_server::open_store_for_config(&cfg).unwrap());
    assert_eq!(
        demo_store.list_tournaments(None, None).unwrap().len(),
        0,
        "demo store must start empty, not inherit the disk DB"
    );
    hb_server::demo::seed_demo_store(&demo_store, hb_server::demo::DEMO_PASSCODE).unwrap();
    let state = AppState::new(demo_store, cfg);
    let r = hb_server::build_router(Arc::clone(&state));

    let reset = req(&r, "POST", "/api/demo/reset", "{}").await;
    assert_eq!(reset.status(), StatusCode::OK);
    let _ = axum::body::to_bytes(reset.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(state.store.list_tournaments(None, None).unwrap().len(), 4);

    // Re-open the real disk DB and prove existing production data is untouched.
    let real = Store::open(&disk_db).unwrap();
    let items = real.list_tournaments(None, None).unwrap();
    assert_eq!(
        items.len(),
        1,
        "configured disk DB tournaments changed: {items:?}"
    );
    assert_eq!(items[0].name, "Real Shop FNM");
    assert_eq!(items[0].state, TournamentStatus::Lobby);
    let snap = real.get_snapshot(&items[0].id, None).unwrap();
    assert_eq!(snap.participants.len(), 1);
    assert_eq!(snap.participants[0].display_name, "Alice");
    // The disk DB must still hold its own passcode/state, not the demo seed.
    assert!(
        !real
            .list_tournaments(None, None)
            .unwrap()
            .iter()
            .any(|t| t.name == "Friday Night Swiss"),
        "demo seed leaked into the on-disk database"
    );
}

/// Blocker 2 regression: six concurrent resets are serialized and leave exactly
/// the three clean seeded demo tournaments, with no duplicates or interleaving.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn demo_reset_concurrent_requests_stay_clean_and_serialized() {
    let (r, s) = app(true);
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let r = r.clone();
        tasks.spawn(async move {
            let resp = req(&r, "POST", "/api/demo/reset", "{}").await;
            let status = resp.status();
            let cookie = resp.headers().get("set-cookie").cloned();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, cookie, body)
        });
    }
    let mut completed = 0;
    while let Some(joined) = tasks.join_next().await {
        let (status, cookie, body) = joined.unwrap();
        assert_eq!(
            status,
            StatusCode::OK,
            "reset failed: {}",
            String::from_utf8_lossy(&body)
        );
        let v: serde_json::Value =
            serde_json::from_slice(&body).expect("reset body must be valid JSON");
        assert_eq!(v["ok"], true, "body: {v}");
        assert!(v["lobby_id"].as_str().is_some(), "body: {v}");
        assert!(v["live_id"].as_str().is_some(), "body: {v}");
        assert!(v["past_id"].as_str().is_some(), "body: {v}");
        assert!(v["knockout_id"].as_str().is_some(), "body: {v}");
        let cookie = cookie.expect("reset must set the organizer cookie");
        assert!(cookie.to_str().unwrap().starts_with("hb_admin="));
        completed += 1;
    }
    assert_eq!(completed, 6, "all six concurrent resets must complete");

    let tours = s.store.list_tournaments(None, None).unwrap();
    assert_eq!(
        tours.len(),
        4,
        "expected exactly the 4 seeded tournaments, got {:?}",
        tours.iter().map(|t| t.name.as_str()).collect::<Vec<_>>()
    );
    let mut names: Vec<&str> = tours.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "Friday Night Swiss",
            "Holiday Knockout",
            "Store Championship",
            "Summer Showdown"
        ]
    );

    let friday = tours
        .iter()
        .find(|t| t.name == "Friday Night Swiss")
        .unwrap();
    assert_eq!(friday.state, TournamentStatus::Lobby);
    assert_eq!(friday.participant_count, 5);

    let champs = tours
        .iter()
        .find(|t| t.name == "Store Championship")
        .unwrap();
    assert_eq!(champs.state, TournamentStatus::InProgress);
    assert_eq!(champs.current_round, 2);
    assert_eq!(champs.participant_count, 9);
    let snap = s.store.get_snapshot(&champs.id, None).unwrap();
    assert_eq!(snap.participants.len(), 9);
    let r2 = snap
        .rounds
        .iter()
        .find(|r| r.number == 2)
        .expect("Store Championship must have an active round 2");
    let statuses: Vec<MatchStatus> = r2.matches.iter().map(|m| m.status).collect();
    assert_eq!(statuses.len(), 5, "round 2 statuses: {statuses:?}");
    for want in [
        MatchStatus::Open,
        MatchStatus::PendingConfirm,
        MatchStatus::Disputed,
        MatchStatus::Confirmed,
        MatchStatus::Bye,
    ] {
        assert!(
            statuses.contains(&want),
            "round 2 missing {want:?}: {statuses:?}"
        );
    }

    let summer = tours
        .iter()
        .find(|t| t.name == "Summer Showdown")
        .unwrap();
    assert_eq!(summer.state, TournamentStatus::Completed);
    assert_eq!(summer.participant_count, 4);
}

/// Blocker 2 regression: a seed failure during reset must leave the existing
/// store 100% untouched (fresh connection is dropped, nothing is swapped in).
#[tokio::test]
async fn demo_reset_failure_preserves_existing_store() {
    let store = Store::open_in_memory().unwrap();
    hb_server::demo::seed_demo_store(&store, hb_server::demo::DEMO_PASSCODE).unwrap();
    let tours = store.list_tournaments(None, None).unwrap();
    assert_eq!(tours.len(), 4);
    let lobby = tours
        .iter()
        .find(|t| t.name == "Friday Night Swiss")
        .unwrap();
    store.join_tournament(&lobby.id, "Sentinel Walker").unwrap();
    let before = store.get_snapshot(&lobby.id, None).unwrap();
    assert_eq!(before.participants.len(), 6);

    let result: Result<(), StoreError> = hb_server::demo::reset_demo_store_with(&store, |_| {
        Err(StoreError::InvalidState("simulated seed failure"))
    });
    assert!(
        matches!(
            result,
            Err(StoreError::InvalidState("simulated seed failure"))
        ),
        "expected the simulated seed failure to surface"
    );

    // The existing store is preserved exactly: same tournaments, same sentinel
    // walk-in player, same revisions and rounds.
    let after_tours = store.list_tournaments(None, None).unwrap();
    assert_eq!(after_tours.len(), 4);
    let after = store.get_snapshot(&lobby.id, None).unwrap();
    assert_eq!(after.participants.len(), 6);
    assert!(
        after
            .participants
            .iter()
            .any(|p| p.display_name == "Sentinel Walker"),
        "sentinel walk-in player was lost"
    );
    assert_eq!(
        after.tournament.revision, before.tournament.revision,
        "store revision changed despite failed reset"
    );
    assert_eq!(after.rounds.len(), before.rounds.len());
}
