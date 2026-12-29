-- ============================================================================
-- HomeBracket 0001_init.sql — SQLite WAL schema (task t2-rust-store).
--
-- Enum CHECK values are letter-for-letter the hb-core wire enums
-- (crates/hb-core/src/domain.rs, serde SCREAMING_SNAKE_CASE):
--   Format            SWISS_TOP_CUT | SINGLE_ELIMINATION
--   TournamentStatus  LOBBY | IN_PROGRESS | COMPLETED
--   RoundStage        SWISS | TOP_CUT | ELIMINATION
--   RoundStatus       SCHEDULED | ACTIVE | COMPLETED
--   MatchStatus       SCHEDULED | OPEN | PENDING_CONFIRM | DISPUTED |
--                     CONFIRMED | BYE | VOIDED
--   ResolvedBy        DUAL_CONFIRM | ADMIN_OVERRIDE | BYE
--   ParticipantStatus REGISTERED | ACTIVE | DROPPED
--
-- PRAGMAs are applied by the connection runner (db.rs), never here:
--   journal_mode=WAL; foreign_keys=ON; busy_timeout=5000;
--   synchronous=NORMAL; secure_delete=ON.
-- Timestamps are Unix epoch milliseconds UTC; external ids are UUIDv7 TEXT;
-- internal row ids are INTEGER PRIMARY KEY and are never serialized.
-- The schema_migrations bookkeeping table is created by the runner before this
-- file executes; this migration owns exactly the 14 domain tables below.
-- Zero PII: no email, phone, IP, user-agent, device id, fingerprint or
-- cookie/token plaintext column exists anywhere in this schema.
-- ============================================================================

CREATE TABLE app_settings (
  key         TEXT PRIMARY KEY CHECK (length(key) BETWEEN 1 AND 64),
  value       TEXT NOT NULL,
  updated_at  INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE presets (
  id                TEXT PRIMARY KEY CHECK (
                      length(id) = 36 AND lower(id) = id
                      AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                      AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                      AND substr(id, 15, 1) = '7'
                      AND id NOT GLOB '*[^0-9a-f-]*'),
  name              TEXT NOT NULL COLLATE NOCASE UNIQUE
                    CHECK (length(trim(name)) BETWEEN 1 AND 512),
  series_tag        TEXT CHECK (series_tag IS NULL OR length(series_tag) BETWEEN 1 AND 2048),
  format            TEXT NOT NULL CHECK (format IN ('SWISS_TOP_CUT', 'SINGLE_ELIMINATION')),
  swiss_rounds      INTEGER CHECK (swiss_rounds IS NULL OR swiss_rounds BETWEEN 1 AND 16),
  top_cut_size      INTEGER CHECK (top_cut_size IS NULL OR top_cut_size IN (2, 4, 8)),
  tables_count      INTEGER CHECK (tables_count IS NULL OR tables_count BETWEEN 1 AND 128),
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  CHECK (top_cut_size IS NULL OR format = 'SWISS_TOP_CUT'),
  CHECK (swiss_rounds IS NULL OR format = 'SWISS_TOP_CUT'),
  CHECK (format <> 'SINGLE_ELIMINATION' OR (swiss_rounds IS NULL AND top_cut_size IS NULL))
);

CREATE TABLE tournaments (
  id                    TEXT PRIMARY KEY CHECK (
                          length(id) = 36 AND lower(id) = id
                          AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                          AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                          AND substr(id, 15, 1) = '7'
                          AND id NOT GLOB '*[^0-9a-f-]*'),
  name                  TEXT NOT NULL CHECK (length(trim(name)) BETWEEN 1 AND 2048),
  series_tag            TEXT CHECK (series_tag IS NULL OR length(series_tag) BETWEEN 1 AND 2048),
  format                TEXT NOT NULL CHECK (format IN ('SWISS_TOP_CUT', 'SINGLE_ELIMINATION')),
  state                 TEXT NOT NULL DEFAULT 'LOBBY'
                        CHECK (state IN ('LOBBY', 'IN_PROGRESS', 'COMPLETED')),
  registration_open     INTEGER NOT NULL DEFAULT 1 CHECK (registration_open IN (0, 1)),
  -- Planned Swiss rounds while in LOBBY (0 = engine default); the resolved
  -- round total after start (Swiss rounds, or log2(field) for elimination).
  round_count           INTEGER NOT NULL DEFAULT 0 CHECK (round_count BETWEEN 0 AND 16),
  top_cut_size          INTEGER CHECK (top_cut_size IS NULL OR top_cut_size IN (2, 4, 8)),
  current_round         INTEGER NOT NULL DEFAULT 0 CHECK (current_round BETWEEN 0 AND 24),
  seed                  INTEGER NOT NULL CHECK (seed >= 0),
  max_participants      INTEGER NOT NULL DEFAULT 64 CHECK (max_participants BETWEEN 2 AND 256),
  tables_count          INTEGER CHECK (tables_count IS NULL OR tables_count BETWEEN 1 AND 128),
  revision              INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
  preset_id             TEXT REFERENCES presets(id) ON DELETE SET NULL,
  created_at            INTEGER NOT NULL,
  updated_at            INTEGER NOT NULL,
  started_at            INTEGER,
  completed_at          INTEGER,
  credential_purged_at  INTEGER,
  archived_at           INTEGER,
  CHECK (top_cut_size IS NULL OR format = 'SWISS_TOP_CUT'),
  CHECK ((state = 'LOBBY') = (started_at IS NULL)),
  CHECK (state <> 'LOBBY' OR current_round = 0),
  CHECK (state = 'LOBBY' OR (round_count BETWEEN 1 AND 16 AND registration_open = 0)),
  CHECK ((state = 'COMPLETED') = (completed_at IS NOT NULL)),
  CHECK ((state = 'COMPLETED') = (credential_purged_at IS NOT NULL))
);

CREATE TABLE participants (
  id              TEXT PRIMARY KEY CHECK (
                    length(id) = 36 AND lower(id) = id
                    AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                    AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                    AND substr(id, 15, 1) = '7'
                    AND id NOT GLOB '*[^0-9a-f-]*'),
  tournament_id   TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  display_name    TEXT NOT NULL CHECK (length(trim(display_name)) BETWEEN 1 AND 2048),
  -- Case-folded uniqueness key (hb-core normalize_key); never serialized.
  name_key        TEXT NOT NULL CHECK (length(name_key) BETWEEN 1 AND 2048),
  seed            INTEGER NOT NULL CHECK (seed BETWEEN 1 AND 256),
  status          TEXT NOT NULL DEFAULT 'REGISTERED'
                  CHECK (status IN ('REGISTERED', 'ACTIVE', 'DROPPED')),
  entry_round     INTEGER NOT NULL DEFAULT 1 CHECK (entry_round BETWEEN 1 AND 26),
  joined_at       INTEGER NOT NULL,
  dropped_at      INTEGER,
  anonymized_at   INTEGER,
  UNIQUE (id, tournament_id),
  UNIQUE (tournament_id, seed),
  CHECK ((status = 'DROPPED') = (dropped_at IS NOT NULL))
);

CREATE TABLE admin_sessions (
  id            INTEGER PRIMARY KEY,
  token_hash    TEXT NOT NULL UNIQUE CHECK (length(token_hash) = 64 AND token_hash NOT GLOB '*[^0-9a-f]*'),
  created_at    INTEGER NOT NULL,
  last_seen_at  INTEGER NOT NULL,
  expires_at    INTEGER NOT NULL,
  revoked_at    INTEGER,
  CHECK (expires_at > created_at),
  CHECK (last_seen_at >= created_at)
);

CREATE TABLE participant_sessions (
  id              INTEGER PRIMARY KEY,
  tournament_id   TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  participant_id  TEXT NOT NULL,
  token_hash      TEXT NOT NULL UNIQUE CHECK (length(token_hash) = 64 AND token_hash NOT GLOB '*[^0-9a-f]*'),
  created_at      INTEGER NOT NULL,
  last_seen_at    INTEGER NOT NULL,
  expires_at      INTEGER NOT NULL,
  revoked_at      INTEGER,
  FOREIGN KEY (participant_id, tournament_id) REFERENCES participants(id, tournament_id) ON DELETE CASCADE,
  CHECK (expires_at > created_at),
  CHECK (last_seen_at >= created_at)
);

CREATE TABLE recovery_tokens (
  id              TEXT PRIMARY KEY CHECK (
                    length(id) = 36 AND lower(id) = id
                    AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                    AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                    AND substr(id, 15, 1) = '7'
                    AND id NOT GLOB '*[^0-9a-f-]*'),
  tournament_id   TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  participant_id  TEXT NOT NULL,
  token_hash      TEXT NOT NULL UNIQUE CHECK (length(token_hash) = 64 AND token_hash NOT GLOB '*[^0-9a-f]*'),
  created_at      INTEGER NOT NULL,
  expires_at      INTEGER NOT NULL,
  redeemed_at     INTEGER,
  FOREIGN KEY (participant_id, tournament_id) REFERENCES participants(id, tournament_id) ON DELETE CASCADE,
  CHECK (expires_at > created_at),
  CHECK (redeemed_at IS NULL OR redeemed_at >= created_at)
);

CREATE TABLE rounds (
  id               TEXT PRIMARY KEY CHECK (
                     length(id) = 36 AND lower(id) = id
                     AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                     AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                     AND substr(id, 15, 1) = '7'
                     AND id NOT GLOB '*[^0-9a-f-]*'),
  tournament_id    TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  number           INTEGER NOT NULL CHECK (number BETWEEN 1 AND 24),
  stage            TEXT NOT NULL CHECK (stage IN ('SWISS', 'TOP_CUT', 'ELIMINATION')),
  status           TEXT NOT NULL DEFAULT 'SCHEDULED'
                   CHECK (status IN ('SCHEDULED', 'ACTIVE', 'COMPLETED')),
  forced_rematch   INTEGER NOT NULL DEFAULT 0 CHECK (forced_rematch IN (0, 1)),
  created_at       INTEGER NOT NULL,
  completed_at     INTEGER,
  UNIQUE (tournament_id, number),
  UNIQUE (id, tournament_id),
  UNIQUE (id, number),
  CHECK ((status = 'COMPLETED') = (completed_at IS NOT NULL))
);

CREATE TABLE matches (
  id              TEXT PRIMARY KEY CHECK (
                    length(id) = 36 AND lower(id) = id
                    AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                    AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                    AND substr(id, 15, 1) = '7'
                    AND id NOT GLOB '*[^0-9a-f-]*'),
  tournament_id   TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  round_id        TEXT NOT NULL,
  round_number    INTEGER NOT NULL CHECK (round_number BETWEEN 1 AND 24),
  match_index     INTEGER NOT NULL CHECK (match_index BETWEEN 0 AND 255),
  table_number    INTEGER CHECK (table_number IS NULL OR table_number BETWEEN 1 AND 256),
  status          TEXT NOT NULL DEFAULT 'SCHEDULED'
                  CHECK (status IN ('SCHEDULED', 'OPEN', 'PENDING_CONFIRM', 'DISPUTED',
                                    'CONFIRMED', 'BYE', 'VOIDED')),
  next_match_id   TEXT REFERENCES matches(id),
  next_slot       INTEGER CHECK (next_slot IN (0, 1)),
  winner_id       TEXT REFERENCES participants(id),
  resolved_by     TEXT CHECK (resolved_by IS NULL OR
                    resolved_by IN ('DUAL_CONFIRM', 'ADMIN_OVERRIDE', 'BYE')),
  completed_at    INTEGER,
  created_at      INTEGER NOT NULL,
  updated_at      INTEGER NOT NULL,
  UNIQUE (round_id, match_index),
  UNIQUE (id, tournament_id),
  UNIQUE (id, round_number),
  FOREIGN KEY (round_id, tournament_id) REFERENCES rounds(id, tournament_id) ON DELETE CASCADE,
  FOREIGN KEY (round_id, round_number) REFERENCES rounds(id, number) ON DELETE CASCADE,
  CHECK (next_match_id IS NULL OR next_match_id <> id),
  CHECK ((next_match_id IS NULL) = (next_slot IS NULL)),
  CHECK (
    (status IN ('CONFIRMED', 'BYE') AND winner_id IS NOT NULL AND resolved_by IS NOT NULL AND completed_at IS NOT NULL)
    OR (status IN ('SCHEDULED', 'OPEN', 'PENDING_CONFIRM', 'DISPUTED', 'VOIDED') AND winner_id IS NULL AND resolved_by IS NULL AND completed_at IS NULL)
  ),
  CHECK (status <> 'BYE' OR (table_number IS NULL AND resolved_by = 'BYE')),
  CHECK (status = 'BYE' OR resolved_by IS NULL OR resolved_by <> 'BYE'),
  CHECK (status <> 'CONFIRMED' OR resolved_by IN ('DUAL_CONFIRM', 'ADMIN_OVERRIDE'))
);

CREATE TABLE match_seats (
  match_id        TEXT NOT NULL,
  tournament_id   TEXT NOT NULL,
  slot            INTEGER NOT NULL CHECK (slot IN (0, 1)),
  participant_id  TEXT NOT NULL,
  PRIMARY KEY (match_id, slot),
  UNIQUE (match_id, participant_id),
  FOREIGN KEY (match_id, tournament_id) REFERENCES matches(id, tournament_id) ON DELETE CASCADE,
  FOREIGN KEY (participant_id, tournament_id) REFERENCES participants(id, tournament_id) ON DELETE CASCADE
) WITHOUT ROWID;

CREATE TABLE result_submissions (
  id              INTEGER PRIMARY KEY,
  match_id        TEXT NOT NULL,
  tournament_id   TEXT NOT NULL,
  participant_id  TEXT NOT NULL,
  outcome         TEXT NOT NULL CHECK (outcome IN ('WIN', 'LOSS')),
  submitted_at    INTEGER NOT NULL,
  UNIQUE (match_id, participant_id),
  FOREIGN KEY (match_id, tournament_id) REFERENCES matches(id, tournament_id) ON DELETE CASCADE,
  FOREIGN KEY (participant_id, tournament_id) REFERENCES participants(id, tournament_id) ON DELETE CASCADE
);

CREATE TABLE audit_events (
  id              INTEGER PRIMARY KEY,
  tournament_id   TEXT REFERENCES tournaments(id) ON DELETE CASCADE,
  occurred_at     INTEGER NOT NULL,
  actor_type      TEXT NOT NULL CHECK (actor_type IN ('ORGANIZER', 'SYSTEM')),
  action          TEXT NOT NULL CHECK (action IN (
                    'TOURNAMENT_CREATED', 'TOURNAMENT_STARTED', 'TOURNAMENT_CONCLUDED',
                    'TOURNAMENT_AUTO_COMPLETED', 'TOURNAMENT_DELETED', 'RUN_AGAIN', 'TV_PINNED', 'TV_UNPINNED',
                    'PRESET_CREATED', 'PRESET_DELETED',
                    'PARTICIPANT_ADDED', 'PARTICIPANT_RENAMED', 'PARTICIPANT_DROPPED',
                    'PARTICIPANT_REENTERED', 'BYE_SWAPPED', 'SEATS_SWAPPED',
                    'MATCH_OVERRIDE', 'FORFEIT_AWARDED',
                    'RECOVERY_ISSUED', 'RECOVERY_REDEEMED', 'RECOVERY_REDEEM_REFUSED',
                    'REGULAR_TALLY_RECORDED', 'REGULAR_ALIAS_MERGED', 'REGULAR_FORGOTTEN',
                    'REGULAR_RETENTION_SWEEP', 'SETTINGS_UPDATED', 'ROUND_FORCED_REMATCH',
                    'PASSCODE_CHANGED'
                  )),
  target_kind     TEXT CHECK (target_kind IS NULL OR length(target_kind) BETWEEN 1 AND 32),
  target_id       TEXT CHECK (target_id IS NULL OR length(target_id) BETWEEN 1 AND 128),
  reason          TEXT CHECK (reason IS NULL OR length(reason) BETWEEN 1 AND 2048),
  detail_json     TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail_json)),
  CHECK (action <> 'MATCH_OVERRIDE' OR reason IS NOT NULL)
);

CREATE TABLE regular_aliases (
  id                TEXT PRIMARY KEY CHECK (
                      length(id) = 36 AND lower(id) = id
                      AND substr(id, 9, 1) = '-' AND substr(id, 14, 1) = '-'
                      AND substr(id, 19, 1) = '-' AND substr(id, 24, 1) = '-'
                      AND substr(id, 15, 1) = '7'
                      AND id NOT GLOB '*[^0-9a-f-]*'),
  display_alias     TEXT NOT NULL CHECK (length(trim(display_alias)) BETWEEN 1 AND 2048),
  alias_key         TEXT NOT NULL UNIQUE CHECK (length(alias_key) BETWEEN 1 AND 2048),
  first_seen_at     INTEGER NOT NULL,
  last_seen_at      INTEGER NOT NULL,
  attendance_count  INTEGER NOT NULL DEFAULT 0 CHECK (attendance_count >= 0),
  merged_into_id    TEXT REFERENCES regular_aliases(id),
  anonymized_at     INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  CHECK (merged_into_id IS NULL OR merged_into_id <> id),
  CHECK (last_seen_at >= first_seen_at)
);

CREATE TABLE regular_attendances (
  id              INTEGER PRIMARY KEY,
  alias_id        TEXT NOT NULL REFERENCES regular_aliases(id) ON DELETE CASCADE,
  tournament_id   TEXT NOT NULL REFERENCES tournaments(id) ON DELETE CASCADE,
  participant_id  TEXT REFERENCES participants(id) ON DELETE SET NULL,
  checked_in_at   INTEGER NOT NULL,
  source          TEXT NOT NULL CHECK (source IN ('ORGANIZER_TALLY', 'COUNTER_ADD')),
  UNIQUE (alias_id, tournament_id)
);

-- ---------------------------------------------------------------------------
-- Indexes
-- ---------------------------------------------------------------------------
CREATE UNIQUE INDEX uq_participants_active_name
  ON participants (tournament_id, name_key)
  WHERE status IN ('REGISTERED', 'ACTIVE') AND anonymized_at IS NULL;
CREATE INDEX idx_participants_tournament_status ON participants (tournament_id, status, seed);

CREATE INDEX idx_participant_sessions_participant ON participant_sessions (participant_id, revoked_at);
CREATE INDEX idx_participant_sessions_expires ON participant_sessions (expires_at);
CREATE INDEX idx_admin_sessions_expires ON admin_sessions (expires_at);
CREATE INDEX idx_recovery_tokens_participant ON recovery_tokens (participant_id, redeemed_at, expires_at);
CREATE INDEX idx_recovery_tokens_expires ON recovery_tokens (expires_at);

CREATE UNIQUE INDEX uq_matches_round_table ON matches (round_id, table_number) WHERE table_number IS NOT NULL;
CREATE UNIQUE INDEX uq_matches_next_slot ON matches (next_match_id, next_slot) WHERE next_match_id IS NOT NULL;
CREATE INDEX idx_matches_round ON matches (round_id, match_index);
CREATE INDEX idx_matches_tournament_status ON matches (tournament_id, status);

CREATE INDEX idx_match_seats_participant ON match_seats (participant_id);
CREATE INDEX idx_result_submissions_match ON result_submissions (match_id);
CREATE INDEX idx_result_submissions_tournament ON result_submissions (tournament_id);
CREATE INDEX idx_audit_events_tournament ON audit_events (tournament_id, occurred_at, id);
CREATE INDEX idx_audit_events_time ON audit_events (occurred_at, id);
CREATE INDEX idx_regular_attendances_alias ON regular_attendances (alias_id, tournament_id);
CREATE INDEX idx_regular_attendances_tournament ON regular_attendances (tournament_id);
CREATE INDEX idx_regular_attendances_participant ON regular_attendances (participant_id);
CREATE INDEX idx_regular_aliases_last_seen ON regular_aliases (last_seen_at);
CREATE INDEX idx_tournaments_state_created ON tournaments (state, created_at);
CREATE INDEX idx_tournaments_series ON tournaments (series_tag, created_at);

-- ---------------------------------------------------------------------------
-- Triggers
-- ---------------------------------------------------------------------------

-- Audit log is append-only: every UPDATE and DELETE aborts.
CREATE TRIGGER audit_events_no_update
BEFORE UPDATE ON audit_events
BEGIN
  SELECT RAISE(ABORT, 'audit_events is append-only');
END;

CREATE TRIGGER audit_events_no_delete
BEFORE DELETE ON audit_events
BEGIN
  SELECT RAISE(ABORT, 'audit_events is append-only');
END;

-- Result submissions are immutable evidence: never updated, and deletable
-- only for cancel-submit while the match is PENDING_CONFIRM.
CREATE TRIGGER result_submissions_no_update
BEFORE UPDATE ON result_submissions
BEGIN
  SELECT RAISE(ABORT, 'result_submissions are immutable');
END;

CREATE TRIGGER result_submissions_cancel_only
BEFORE DELETE ON result_submissions
WHEN EXISTS (
  SELECT 1 FROM matches WHERE id = OLD.match_id AND status <> 'PENDING_CONFIRM'
)
BEGIN
  SELECT RAISE(ABORT, 'result_submissions are deletable only while the match is PENDING_CONFIRM');
END;

-- A participant holds at most one seat per round (BYE matches included).
-- Seat swaps delete the affected seats before re-inserting, so these triggers
-- never observe a transient duplicate.
CREATE TRIGGER match_seats_one_per_round_ins
BEFORE INSERT ON match_seats
WHEN EXISTS (
  SELECT 1
  FROM match_seats ms
  JOIN matches m  ON m.id  = ms.match_id
  JOIN matches nm ON nm.id = NEW.match_id
  WHERE ms.participant_id = NEW.participant_id
    AND m.round_id = nm.round_id
)
BEGIN
  SELECT RAISE(ABORT, 'participant already seated in round');
END;

CREATE TRIGGER match_seats_one_per_round_upd
BEFORE UPDATE OF participant_id, match_id ON match_seats
WHEN EXISTS (
  SELECT 1
  FROM match_seats ms
  JOIN matches m  ON m.id  = ms.match_id
  JOIN matches nm ON nm.id = NEW.match_id
  WHERE ms.participant_id = NEW.participant_id
    AND m.round_id = nm.round_id
    AND NOT (ms.match_id = OLD.match_id AND ms.slot = OLD.slot)
)
BEGIN
  SELECT RAISE(ABORT, 'participant already seated in round');
END;
