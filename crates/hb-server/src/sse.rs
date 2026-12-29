//! SSE hub: per-tournament + global TV + admin fanout with connection caps.
//!
//! Every stream emits an authoritative `snapshot` immediately on connect and
//! again after every committed mutation that concerns it, a `revision` event
//! per bump, `tv_pinned` on pin changes (TV and admin streams ONLY), 
//! `tournament.completed` on conclusion and a `ping` every 15 s. Mutation
//! broadcasts happen strictly AFTER the store transaction commits. Connections
//! are capped (256 global, 128 per tournament, 2 per session; 503 SSE_CAPACITY +
//! Retry-After) with in-memory, identity-free counters.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use futures_util::Stream;
use tokio::sync::broadcast;

use hb_core::dto::{CompletedEvent, PingEvent, RevisionEvent, TvPinnedEvent};

use crate::routes::{build_admin_list_json, build_tv_envelope, build_tournament_envelope, SessionContext};
use crate::AppState;

/// Committed-mutation notice. Snapshot JSON is rebuilt per connected viewer
/// (the participant `me` block is cookie-scoped), so the hub only carries ids.
#[derive(Clone, Debug)]
pub enum HubMessage {
    Revision { tournament_id: String, revision: u64 },
    TvPinned { tournament_id: Option<String>, revision: u64, pinned_at: Option<i64> },
    Completed { tournament_id: String, revision: u64, completed_at: i64 },
}

#[derive(Clone, Copy, Debug)]
pub struct SseCaps {
    pub global: usize,
    pub per_tournament: usize,
    pub per_session: usize,
}

struct Counts {
    global: usize,
    per_tournament: HashMap<String, usize>,
    per_session: HashMap<String, usize>,
}

/// The broadcast hub. One channel; tournament streams filter by id. Cheap at
/// shop scale (<= 256 connections) and impossible to dead-lock.
pub struct SseHub {
    tx: broadcast::Sender<HubMessage>,
    counts: Mutex<Counts>,
    caps: SseCaps,
}

/// RAII guard held for the lifetime of one SSE connection.
pub struct SseSlot {
    hub: Arc<SseHub>,
    tournament_id: Option<String>,
    session_key: Option<String>,
}

impl Drop for SseSlot {
    fn drop(&mut self) {
        let mut counts = self.hub.counts.lock().expect("sse counts mutex poisoned");
        counts.global = counts.global.saturating_sub(1);
        if let Some(tid) = &self.tournament_id {
            if let Some(entry) = counts.per_tournament.get_mut(tid) {
                *entry = entry.saturating_sub(1);
                if *entry == 0 {
                    counts.per_tournament.remove(tid);
                }
            }
        }
        if let Some(key) = &self.session_key {
            if let Some(entry) = counts.per_session.get_mut(key) {
                *entry = entry.saturating_sub(1);
                if *entry == 0 {
                    counts.per_session.remove(key);
                }
            }
        }
    }
}

impl SseHub {
    pub fn new(caps: SseCaps) -> Self {
        let (tx, _) = broadcast::channel(512);
        SseHub {
            tx,
            counts: Mutex::new(Counts {
                global: 0,
                per_tournament: HashMap::new(),
                per_session: HashMap::new(),
            }),
            caps,
        }
    }

    /// Build the hub behind an Arc (connection slots hold it for their Drop).
    pub fn new_shared(caps: SseCaps) -> Arc<Self> {
        Arc::new(Self::new(caps))
    }

    /// Publish after commit; no listeners is not an error.
    pub fn publish(&self, message: HubMessage) {
        let _ = self.tx.send(message);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HubMessage> {
        self.tx.subscribe()
    }

    /// Acquire one connection slot; Err = over capacity (503 SSE_CAPACITY).
    pub fn acquire(
        self: &Arc<Self>,
        tournament_id: Option<&str>,
        session_key: Option<&str>,
    ) -> Result<SseSlot, ()> {
        let mut counts = self.counts.lock().expect("sse counts mutex poisoned");
        if counts.global >= self.caps.global {
            return Err(());
        }
        if let Some(tid) = tournament_id {
            if counts.per_tournament.get(tid).copied().unwrap_or(0) >= self.caps.per_tournament {
                return Err(());
            }
        }
        if let Some(key) = session_key {
            if counts.per_session.get(key).copied().unwrap_or(0) >= self.caps.per_session {
                return Err(());
            }
        }
        counts.global += 1;
        if let Some(tid) = tournament_id {
            *counts.per_tournament.entry(tid.to_string()).or_insert(0) += 1;
        }
        if let Some(key) = session_key {
            *counts.per_session.entry(key.to_string()).or_insert(0) += 1;
        }
        Ok(SseSlot {
            hub: Arc::clone(self),
            tournament_id: tournament_id.map(str::to_string),
            session_key: session_key.map(str::to_string),
        })
    }
}

// ---------------------------------------------------------------------------
// Stream plumbing
// ---------------------------------------------------------------------------

fn sse_event(name: &str, payload: &impl serde::Serialize) -> Event {
    Event::default()
        .event(name.to_string())
        .data(serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string()))
}

fn ping_event(state: &AppState) -> Event {
    let now = state.store.now_ms();
    sse_event("ping", &PingEvent { server_time: now })
}

/// B8: re-verify the viewer's session on every revision tick. The cookie was
/// resolved once at connect; a session that has since been revoked, purged
/// (leave, drop, conclusion) or expired downgrades `me` to None IMMEDIATELY, so
/// no private `me` block (participant row, `my_submission`) is ever streamed
/// after revocation. Read-only and identity-free: one hash lookup per tick.
fn reverify_viewer(state: &AppState, tournament_id: &str, me: &mut Option<SessionContext>) {
    if let Some(ctx) = me {
        match state.store.participant_session_is_live(tournament_id, &ctx.token) {
            Ok(Some((participant, expires_at))) => {
                ctx.participant = participant;
                ctx.expires_at = expires_at;
            }
            _ => *me = None,
        }
    }
}

/// Tournament stream: initial snapshot, revision + snapshot per mutation,
/// tournament.completed, 15 s pings. `tv_pinned` is NEVER forwarded here (B8):
/// it is a TV / admin stream event and may name a different tournament.
pub fn tournament_sse(
    state: Arc<AppState>,
    tournament_id: String,
    me: Option<SessionContext>,
    slot: SseSlot,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = async_stream::stream! {
        // Keep the connection-cap guard alive for the whole stream lifetime.
        let _connection_slot = slot;
        let mut rx = state.sse.subscribe();
        let mut ping = tokio::time::interval(Duration::from_millis(state.config.sse_ping_interval_ms.max(50)));
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut me = me;

        if let Ok(envelope) = build_tournament_envelope(&state, &tournament_id, me.as_ref()) {
            yield Ok(sse_event("snapshot", &envelope));
        }
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    yield Ok(ping_event(&state));
                }
                message = rx.recv() => {
                    match message {
                        Ok(HubMessage::Revision { tournament_id: tid, revision }) if tid == tournament_id => {
                            reverify_viewer(&state, &tournament_id, &mut me);
                            yield Ok(sse_event("revision", &RevisionEvent {
                                tournament_id: tid,
                                revision,
                            }));
                            if let Ok(envelope) = build_tournament_envelope(&state, &tournament_id, me.as_ref()) {
                                yield Ok(sse_event("snapshot", &envelope));
                            }
                        }
                        Ok(HubMessage::Completed { tournament_id: tid, revision, completed_at }) if tid == tournament_id => {
                            // Conclusion purges every session: me goes null right here.
                            reverify_viewer(&state, &tournament_id, &mut me);
                            yield Ok(sse_event("tournament.completed", &CompletedEvent {
                                tournament_id: tid,
                                revision,
                                completed_at,
                            }));
                            if let Ok(envelope) = build_tournament_envelope(&state, &tournament_id, me.as_ref()) {
                                yield Ok(sse_event("snapshot", &envelope));
                            }
                        }
                        Ok(HubMessage::TvPinned { .. }) => {
                            // B8: only tv_sse / admin_sse forward tv_pinned.
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            // Buffered frames were dropped: refetch-authoritative.
                            reverify_viewer(&state, &tournament_id, &mut me);
                            if let Ok(envelope) = build_tournament_envelope(&state, &tournament_id, me.as_ref()) {
                                yield Ok(sse_event("snapshot", &envelope));
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };
    Sse::new(stream)
}

/// TV stream: pinned tournament snapshot; tv_pinned on every pin change.
pub fn tv_sse(state: Arc<AppState>, slot: SseSlot) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = async_stream::stream! {
        let _connection_slot = slot;
        let mut rx = state.sse.subscribe();
        let mut ping = tokio::time::interval(Duration::from_millis(state.config.sse_ping_interval_ms.max(50)));
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        if let Ok(envelope) = build_tv_envelope(&state) {
            yield Ok(sse_event("snapshot", &envelope));
        }
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    yield Ok(ping_event(&state));
                }
                message = rx.recv() => {
                    match message {
                        Ok(HubMessage::Revision { tournament_id, .. }) => {
                            // Only interesting when the pinned event moved.
                            if let Ok(Some(pinned)) = state.store.get_tv_pinned() {
                                if pinned.id == tournament_id {
                                    if let Ok(envelope) = build_tv_envelope(&state) {
                                        yield Ok(sse_event("snapshot", &envelope));
                                    }
                                }
                            }
                        }
                        Ok(HubMessage::TvPinned { tournament_id, revision, pinned_at }) => {
                            yield Ok(sse_event("tv_pinned", &TvPinnedEvent {
                                tournament_id,
                                revision,
                                pinned_at,
                            }));
                            if let Ok(envelope) = build_tv_envelope(&state) {
                                yield Ok(sse_event("snapshot", &envelope));
                            }
                        }
                        Ok(HubMessage::Completed { tournament_id, revision, completed_at }) => {
                            if let Ok(Some(pinned)) = state.store.get_tv_pinned() {
                                if pinned.id == tournament_id {
                                    yield Ok(sse_event("tournament.completed", &CompletedEvent {
                                        tournament_id,
                                        revision,
                                        completed_at,
                                    }));
                                    if let Ok(envelope) = build_tv_envelope(&state) {
                                        yield Ok(sse_event("snapshot", &envelope));
                                    }
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            if let Ok(envelope) = build_tv_envelope(&state) {
                                yield Ok(sse_event("snapshot", &envelope));
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };
    Sse::new(stream)
}

/// Admin stream: admin list snapshot, revision + snapshot per tournament
/// mutation anywhere, tv_pinned and tournament.completed pass-through.
pub fn admin_sse(state: Arc<AppState>, slot: SseSlot) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = async_stream::stream! {
        let _connection_slot = slot;
        let mut rx = state.sse.subscribe();
        let mut ping = tokio::time::interval(Duration::from_millis(state.config.sse_ping_interval_ms.max(50)));
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        if let Ok(snapshot) = build_admin_list_json(&state) {
            yield Ok(sse_event("snapshot", &snapshot));
        }
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    yield Ok(ping_event(&state));
                }
                message = rx.recv() => {
                    match message {
                        Ok(HubMessage::Revision { tournament_id, revision }) => {
                            yield Ok(sse_event("revision", &RevisionEvent {
                                tournament_id,
                                revision,
                            }));
                            if let Ok(snapshot) = build_admin_list_json(&state) {
                                yield Ok(sse_event("snapshot", &snapshot));
                            }
                        }
                        Ok(HubMessage::TvPinned { tournament_id, revision, pinned_at }) => {
                            yield Ok(sse_event("tv_pinned", &TvPinnedEvent {
                                tournament_id,
                                revision,
                                pinned_at,
                            }));
                        }
                        Ok(HubMessage::Completed { tournament_id, revision, completed_at }) => {
                            yield Ok(sse_event("tournament.completed", &CompletedEvent {
                                tournament_id,
                                revision,
                                completed_at,
                            }));
                            if let Ok(snapshot) = build_admin_list_json(&state) {
                                yield Ok(sse_event("snapshot", &snapshot));
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            if let Ok(snapshot) = build_admin_list_json(&state) {
                                yield Ok(sse_event("snapshot", &snapshot));
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };
    Sse::new(stream)
}
