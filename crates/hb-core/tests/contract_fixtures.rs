//! B18 / C11 - the committed wire fixtures under `contracts/fixtures/*.json`.
//!
//! `hb-core::dto` is authoritative and `web/src/contracts.ts` is its hand
//! maintained mirror (spec-homebracket.md:291, :449). This test WRITES the
//! fixtures and proves, mechanically, that:
//! - every `pub struct` / `pub enum` in `crates/hb-core/src/dto.rs` has a fixture
//!   (the source file is scanned, so a new DTO without a fixture fails here);
//! - every fixture round-trips through its Rust type field for field;
//! - the five canonical SSE frames ({snapshot, revision, tv_pinned,
//!   tournament.completed, ping}) exist and parse back into `SseEvent`;
//! - no fixture carries a secret or internal key (token_hash, name_key, ...).
//!
//! File names follow the `CONTRACT_FIELDS` keys of contracts.ts; aliased names
//! (Rust MatchSeatView = TS SeatView, PublicActiveEvent = JoinableEvent,
//! ApiErrorBody = ErrorBody) are recorded in `index.json` for the TS mirror test.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;

use hb_core::domain::{
    Format, MatchStatus, Outcome, ParticipantStatus, RoundStage, RoundStatus, TournamentStatus,
};
use hb_core::dto::*;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn fixtures_dir() -> PathBuf {
    repo_root().join("contracts").join("fixtures")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A response DTO fixture: `<file>.json` is the serialized sample.
    Dto,
    /// An SSE frame: `sse_<event>.json` is { "event", "data" }.
    Sse(&'static str),
}

struct Fixture {
    rust_type: &'static str,
    file: &'static str,
    kind: Kind,
    value: Value,
    roundtrip: fn(&Value) -> bool,
}

/// Serialize a typed sample and capture its typed round-trip check.
fn typed<T>(value: T) -> (Value, fn(&Value) -> bool)
where
    T: Serialize + DeserializeOwned + PartialEq + Debug + 'static,
{
    fn check<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &Value) -> bool {
        match serde_json::from_value::<T>(value.clone()) {
            Ok(parsed) => serde_json::to_value(&parsed).map(|again| again == *value).unwrap_or(false),
            Err(_) => false,
        }
    }
    (serde_json::to_value(&value).expect("sample serializes"), check::<T>)
}

fn dto<T: Serialize + DeserializeOwned + PartialEq + Debug + 'static>(
    rust_type: &'static str,
    file: &'static str,
    value: T,
) -> Fixture {
    let (value, roundtrip) = typed(value);
    Fixture { rust_type, file, kind: Kind::Dto, value, roundtrip }
}

fn sse(rust_type: &'static str, event: &'static str, frame: SseEvent) -> Fixture {
    let (inner, roundtrip) = typed(frame);
    let value = json!({ "event": inner["event"], "data": inner["data"] });
    Fixture { rust_type, file: "SseEvent", kind: Kind::Sse(event), value, roundtrip }
}

fn participant(id: &str, name: &str) -> ParticipantView {
    ParticipantView {
        id: id.into(),
        display_name: name.into(),
        seed: 1,
        status: ParticipantStatus::Active,
        entry_round: 1,
        joined_at: 1_798_500_060_000,
        dropped_at: None,
    }
}

fn submission(id: &str) -> SubmissionView {
    SubmissionView { participant_id: id.into(), outcome: Outcome::Win, submitted_at: 1_798_500_600_000 }
}

fn match_view(my: Option<SubmissionView>) -> MatchView {
    MatchView {
        id: "01900000-0000-7000-8000-000000000004".into(),
        round_id: "01900000-0000-7000-8000-000000000005".into(),
        round_number: 1,
        match_index: 0,
        table_number: Some(1),
        status: MatchStatus::PendingConfirm,
        seats: vec![
            MatchSeatView { slot: 0, participant_id: "01900000-0000-7000-8000-000000000003".into() },
            MatchSeatView { slot: 1, participant_id: "01900000-0000-7000-8000-000000000006".into() },
        ],
        next_match_id: None,
        next_slot: None,
        winner_id: None,
        resolved_by: None,
        completed_at: None,
        submission_count: my.iter().count() as u32,
        my_submission: my,
    }
}

fn tournament_view() -> TournamentView {
    TournamentView {
        id: "01900000-0000-7000-8000-000000000001".into(),
        name: "Friday Night Dice Throne".into(),
        series_tag: Some("Dice Throne".into()),
        format: Format::SwissTopCut,
        state: TournamentStatus::InProgress,
        registration_open: false,
        round_count: 3,
        top_cut_size: Some(4),
        current_round: 2,
        max_participants: 64,
        revision: 47,
        created_at: 1_798_500_000_000,
        started_at: Some(1_798_500_300_000),
        completed_at: None,
        credential_purged_at: None,
    }
}

fn tournament_summary() -> TournamentSummary {
    TournamentSummary {
        id: "01900000-0000-7000-8000-000000000001".into(),
        name: "Friday Night Dice Throne".into(),
        series_tag: Some("Dice Throne".into()),
        format: Format::SwissTopCut,
        state: TournamentStatus::InProgress,
        registration_open: false,
        round_count: 3,
        top_cut_size: Some(4),
        current_round: 2,
        participant_count: 8,
        tables_count: Some(6),
        archived_at: None,
        revision: 47,
        created_at: 1_798_500_000_000,
        started_at: Some(1_798_500_300_000),
        completed_at: None,
        credential_purged_at: None,
        preset_id: Some("01900000-0000-7000-8000-000000000002".into()),
        seed: 123_456,
    }
}

fn snapshot() -> TournamentSnapshot {
    TournamentSnapshot {
        tournament: tournament_view(),
        participants: vec![participant("01900000-0000-7000-8000-000000000003", "PixelWizard")],
        rounds: vec![RoundView {
            id: "01900000-0000-7000-8000-000000000005".into(),
            number: 1,
            stage: RoundStage::Swiss,
            status: RoundStatus::Active,
            forced_rematch: false,
            created_at: 1_798_500_300_000,
            completed_at: None,
            matches: vec![match_view(Some(submission("01900000-0000-7000-8000-000000000003")))],
        }],
        standings: vec![StandingRow {
            rank: 1,
            participant_id: "01900000-0000-7000-8000-000000000003".into(),
            display_name: "PixelWizard".into(),
            seed: 1,
            status: ParticipantStatus::Active,
            match_points: 3,
            wins: 2,
            losses: 0,
            byes: 1,
            omw_pct: 66.67,
            oomw_pct: 55.56,
        }],
        server_time: 1_798_501_000_000,
    }
}

fn session_view() -> ParticipantSessionView {
    ParticipantSessionView {
        participant: participant("01900000-0000-7000-8000-000000000003", "PixelWizard"),
        session_expires_at: 1_798_543_200_000,
        current_round: Some(RoundRef {
            id: "01900000-0000-7000-8000-000000000005".into(),
            number: 1,
            stage: RoundStage::Swiss,
        }),
        current_match: Some(match_view(Some(submission("01900000-0000-7000-8000-000000000003")))),
        bye: false,
    }
}

fn envelope() -> SnapshotEnvelope {
    SnapshotEnvelope {
        tournament_id: Some("01900000-0000-7000-8000-000000000001".into()),
        revision: 47,
        snapshot: Some(snapshot()),
        me: Some(session_view()),
    }
}

fn fixtures() -> Vec<Fixture> {
    let mut submissions = BTreeMap::new();
    submissions.insert(
        "01900000-0000-7000-8000-000000000004".to_string(),
        vec![submission("01900000-0000-7000-8000-000000000003")],
    );
    vec![
        dto("TournamentView", "TournamentView", tournament_view()),
        dto("ParticipantView", "ParticipantView", participant("01900000-0000-7000-8000-000000000003", "PixelWizard")),
        dto("MatchSeatView", "SeatView", MatchSeatView { slot: 1, participant_id: "01900000-0000-7000-8000-000000000006".into() }),
        dto("SubmissionView", "SubmissionView", submission("01900000-0000-7000-8000-000000000003")),
        dto("MatchView", "MatchView", match_view(Some(submission("01900000-0000-7000-8000-000000000003")))),
        dto(
            "RoundView",
            "RoundView",
            RoundView {
                id: "01900000-0000-7000-8000-000000000005".into(),
                number: 2,
                stage: RoundStage::TopCut,
                status: RoundStatus::Scheduled,
                forced_rematch: true,
                created_at: 1_798_500_300_000,
                completed_at: None,
                matches: vec![match_view(None)],
            },
        ),
        dto(
            "StandingRow",
            "StandingRow",
            StandingRow {
                rank: 1,
                participant_id: "01900000-0000-7000-8000-000000000003".into(),
                display_name: "PixelWizard".into(),
                seed: 1,
                status: ParticipantStatus::Active,
                match_points: 3,
                wins: 2,
                losses: 0,
                byes: 1,
                omw_pct: 66.67,
                oomw_pct: 55.56,
            },
        ),
        dto("TournamentSnapshot", "TournamentSnapshot", snapshot()),
        dto("RoundRef", "RoundRef", RoundRef { id: "01900000-0000-7000-8000-000000000005".into(), number: 2, stage: RoundStage::TopCut }),
        dto("ParticipantSessionView", "ParticipantSessionView", session_view()),
        dto("SnapshotEnvelope", "SnapshotEnvelope", envelope()),
        dto("TournamentSummary", "TournamentSummary", tournament_summary()),
        dto(
            "AdminSnapshotEnvelope",
            "AdminSnapshotEnvelope",
            AdminSnapshotEnvelope {
                tournament_id: "01900000-0000-7000-8000-000000000001".into(),
                revision: 47,
                snapshot: snapshot(),
                submissions_by_match: submissions,
                active_participant_sessions: 8,
                active_recovery_tokens: 1,
            },
        ),
        dto(
            "PresetView",
            "PresetView",
            PresetView {
                id: "01900000-0000-7000-8000-000000000002".into(),
                name: "Weekly Swiss".into(),
                format: Format::SwissTopCut,
                swiss_rounds: Some(3),
                top_cut_size: Some(4),
                tables_count: Some(6),
                series_tag: Some("Dice Throne".into()),
                created_at: 1,
                updated_at: 2,
            },
        ),
        dto(
            "RegularAliasView",
            "RegularAliasView",
            RegularAliasView {
                id: "01900000-0000-7000-8000-000000000007".into(),
                display_alias: "Dice Goblin".into(),
                first_seen_at: 1,
                last_seen_at: 2,
                attendance_count: 5,
                merged_into_id: None,
                anonymized_at: None,
            },
        ),
        dto(
            "AuditEventView",
            "AuditEventView",
            AuditEventView {
                id: 1,
                tournament_id: Some("01900000-0000-7000-8000-000000000001".into()),
                occurred_at: 3,
                actor_type: "ORGANIZER".into(),
                action: "MATCH_OVERRIDE".into(),
                target_kind: Some("match".into()),
                target_id: Some("01900000-0000-7000-8000-000000000004".into()),
                reason: Some("table 3 mismatch".into()),
                detail: json!({ "match_id": "01900000-0000-7000-8000-000000000004", "submission_count": 2 }),
            },
        ),
        dto(
            "RecoveryView",
            "RecoveryView",
            RecoveryView {
                id: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
                url: "http://192.168.1.10:8080/r/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
                svg: "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".into(),
                expires_at: 1_798_501_300_000,
            },
        ),
        dto(
            "JoinResponse",
            "JoinResponse",
            JoinResponse {
                participant: participant("01900000-0000-7000-8000-000000000003", "PixelWizard"),
                tournament_id: "01900000-0000-7000-8000-000000000001".into(),
                session_expires_at: 1_798_543_200_000,
                already_joined: false,
            },
        ),
        dto(
            "ReportResponse",
            "ReportResponse",
            ReportResponse {
                match_view: match_view(Some(submission("01900000-0000-7000-8000-000000000003"))),
                submission: submission("01900000-0000-7000-8000-000000000003"),
                revision: 48,
            },
        ),
        dto(
            "CancelSubmitResponse",
            "CancelSubmitResponse",
            CancelSubmitResponse { match_view: match_view(None), revision: 49 },
        ),
        dto(
            "RecoveryRedeemResponse",
            "RecoveryRedeemResponse",
            RecoveryRedeemResponse {
                tournament_id: "01900000-0000-7000-8000-000000000001".into(),
                participant_id: "01900000-0000-7000-8000-000000000003".into(),
                display_name: "PixelWizard".into(),
                session_expires_at: 1_798_543_200_000,
            },
        ),
        dto("AdminSessionResponse", "AdminSessionResponse", AdminSessionResponse { authenticated: true, expires_at: 1_798_543_200_000 }),
        dto(
            "Limits",
            "Limits",
            Limits {
                max_participants_default: 64,
                max_participants_hard: 256,
                max_display_name_graphemes: 32,
                max_tournament_name_graphemes: 80,
                max_series_tag_graphemes: 32,
                max_preset_name_graphemes: 32,
                session_ttl_seconds: 43_200,
                recovery_ttl_seconds: 300,
                sse_global_max: 256,
                sse_per_tournament_max: 128,
                sse_per_session_max: 2,
            },
        ),
        dto(
            "ServerConfigResponse",
            "ServerConfigResponse",
            ServerConfigResponse {
                api_version: CONTRACT_VERSION,
                public_url: "http://192.168.1.10:8080".into(),
                lan_url: Some("http://192.168.1.10:8080".into()),
                join_url: "http://192.168.1.10:8080/join".into(),
                tv_url: "http://192.168.1.10:8080/tv".into(),
                admin_url: "http://192.168.1.10:8080/admin".into(),
                controller_display_name: Some("Shop Organizer".into()),
                limits: Limits {
                    max_participants_default: 64,
                    max_participants_hard: 256,
                    max_display_name_graphemes: 32,
                    max_tournament_name_graphemes: 80,
                    max_series_tag_graphemes: 32,
                    max_preset_name_graphemes: 32,
                    session_ttl_seconds: 43_200,
                    recovery_ttl_seconds: 300,
                    sse_global_max: 256,
                    sse_per_tournament_max: 128,
                    sse_per_session_max: 2,
                },
                formats: vec![Format::SwissTopCut, Format::SingleElimination],
                export_version: "1.0".into(),
            },
        ),
        dto("ApiErrorBody", "ErrorBody", ApiErrorBody { code: "NAME_TAKEN".into(), message: "That display name is already in use.".into(), details: None }),
        dto("ApiErrorResponse", "ApiErrorResponse", ApiErrorResponse { error: ApiErrorBody { code: "STALE_REVISION".into(), message: "Someone else moved first.".into(), details: Some(json!({ "revision": 47 })) } }),
        dto(
            "PublicActiveEvent",
            "JoinableEvent",
            PublicActiveEvent {
                id: "01900000-0000-7000-8000-000000000001".into(),
                name: "Friday Night Dice Throne".into(),
                series_tag: Some("Dice Throne".into()),
                state: TournamentStatus::Lobby,
                registration_open: true,
                participant_count: 8,
            },
        ),
        dto(
            "PublicActiveResponse",
            "PublicActiveResponse",
            PublicActiveResponse {
                events: vec![PublicActiveEvent {
                    id: "01900000-0000-7000-8000-000000000001".into(),
                    name: "Friday Night Dice Throne".into(),
                    series_tag: None,
                    state: TournamentStatus::Lobby,
                    registration_open: true,
                    participant_count: 8,
                }],
            },
        ),
        dto(
            "AdminSettings",
            "AdminSettings",
            AdminSettings {
                regulars_retention_days: 90,
                tournament_retention_days: 365,
                controller_display_name: Some("Shop Organizer".into()),
                anon_counter: 3,
                tv_pinned_tournament_id: Some("01900000-0000-7000-8000-000000000001".into()),
            },
        ),
        dto("AdminSnapshot", "AdminSnapshot", AdminSnapshot { tournaments: vec![tournament_summary()] }),
        dto("HealthStatus", "HealthStatus", HealthStatus::Ok),
        dto(
            "HealthResponse",
            "HealthResponse",
            HealthResponse { status: HealthStatus::Ok, version: "0.1.0".into(), schema_version: 1 },
        ),
        dto(
            "RevisionEvent",
            "RevisionEvent",
            RevisionEvent { tournament_id: "01900000-0000-7000-8000-000000000001".into(), revision: 47 },
        ),
        dto("TvPinnedEvent", "TvPinnedEvent", TvPinnedEvent { tournament_id: Some("01900000-0000-7000-8000-000000000001".into()), revision: 47, pinned_at: Some(1_798_501_000_000) }),
        dto(
            "CompletedEvent",
            "CompletedEvent",
            CompletedEvent { tournament_id: "01900000-0000-7000-8000-000000000001".into(), revision: 50, completed_at: 1_798_501_200_000 },
        ),
        dto("PingEvent", "PingEvent", PingEvent { server_time: 1_798_501_000_000 }),
        sse("SseEvent", "snapshot", SseEvent::Snapshot(envelope())),
        sse("SseEvent", "revision", SseEvent::Revision(RevisionEvent { tournament_id: "01900000-0000-7000-8000-000000000001".into(), revision: 47 })),
        sse("SseEvent", "tv_pinned", SseEvent::TvPinned(TvPinnedEvent { tournament_id: None, revision: 0, pinned_at: None })),
        sse("SseEvent", "tournament.completed", SseEvent::Completed(CompletedEvent { tournament_id: "01900000-0000-7000-8000-000000000001".into(), revision: 50, completed_at: 1_798_501_200_000 })),
        sse("SseEvent", "ping", SseEvent::Ping(PingEvent { server_time: 1_798_501_000_000 })),
    ]
}

/// Every `pub struct` / `pub enum` declared in dto.rs.
fn dto_source_type_names() -> Vec<String> {
    let source = std::fs::read_to_string(repo_root().join("crates/hb-core/src/dto.rs")).expect("dto.rs readable");
    let mut names: Vec<String> = source
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            [ "pub struct ", "pub enum " ].iter().find_map(|prefix| trimmed.strip_prefix(prefix))
                .map(|rest| rest.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("").to_string())
        })
        .collect();
    names.sort();
    names
}

const FORBIDDEN_KEYS: &[&str] = &[
    "token_hash", "admin_passcode_hash", "passcode_hash", "recovery_hash", "code_hash", "name_key",
    "alias_key", "settings_json", "session_token", "raw_token", "passcode",
];

fn scan(value: &Value, hits: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                if FORBIDDEN_KEYS.contains(&key.as_str()) {
                    hits.push(key.clone());
                }
                scan(inner, hits);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| scan(item, hits)),
        _ => {}
    }
}

#[test]
fn contract_fixtures_cover_every_dto_and_sse_event() {
    let fixtures = fixtures();
    let dir = fixtures_dir();
    std::fs::create_dir_all(&dir).expect("contracts/fixtures exists");

    // 1. Coverage: the dto.rs type set and the fixture table are the same set.
    let source_types = dto_source_type_names();
    let mut covered: Vec<String> = fixtures.iter().map(|f| f.rust_type.to_string()).collect();
    covered.sort();
    covered.dedup();
    assert_eq!(covered, source_types, "every pub DTO type in dto.rs needs a fixture and vice versa");

    // 2. SSE: exactly the five canonical frames, each parsing back into SseEvent.
    let mut events: Vec<&str> = fixtures.iter().filter_map(|f| match f.kind { Kind::Sse(name) => Some(name), Kind::Dto => None }).collect();
    events.sort_unstable();
    let mut canonical: Vec<&str> = SSE_EVENT_NAMES.to_vec();
    canonical.sort_unstable();
    assert_eq!(events, canonical, "the SSE fixtures are exactly the canonical event names");

    // 3. Write every fixture, read it back, prove the typed round trip, scan for secrets.
    let mut index: Vec<Value> = Vec::new();
    for fixture in &fixtures {
        let file = match fixture.kind {
            Kind::Dto => format!("{}.json", fixture.file),
            Kind::Sse(event) => format!("sse_{event}.json"),
        };
        let path = dir.join(&file);
        let pretty = serde_json::to_string_pretty(&fixture.value).expect("pretty json") + "\n";
        std::fs::write(&path, &pretty).expect("write fixture");
        let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read fixture"))
            .expect("fixture parses as JSON");
        assert_eq!(on_disk, fixture.value, "{file}: on-disk fixture must equal the typed sample");
        assert!((fixture.roundtrip)(&on_disk), "{file} must round-trip through {} field for field", fixture.rust_type);
        let mut hits = Vec::new();
        scan(&on_disk, &mut hits);
        assert!(hits.is_empty(), "{file} leaks secret keys: {hits:?}");
        if let Kind::Sse(event) = fixture.kind {
            assert_eq!(on_disk["event"], event, "{file} carries its event name");
            let frame: SseEvent = serde_json::from_value(on_disk.clone()).expect("SSE frame parses into SseEvent");
            assert_eq!(frame.event_name(), event);
        }
        index.push(json!({ "rust_type": fixture.rust_type, "file": file, "kind": match fixture.kind {
            Kind::Dto => "dto",
            Kind::Sse(_) => "sse",
        }}));
    }
    let manifest = serde_json::to_string_pretty(&json!({
        "contract_version": CONTRACT_VERSION,
        "source": "crates/hb-core/src/dto.rs",
        "mirror": "web/src/contracts.ts",
        "fixtures": index,
    }))
    .expect("manifest json");
    std::fs::write(dir.join("index.json"), manifest + "\n").expect("write index.json");
}
