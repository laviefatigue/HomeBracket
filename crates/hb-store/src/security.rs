//! Credentials and identities: CSPRNG token minting, SHA-256-at-rest hashing,
//! participant/admin session lifecycle and the Argon2id admin passcode
//! (spec 05 sections 1.4 and 5.12, 06 T2/T5, 07 section 4).
//!
//! Raw tokens exist exactly once: in the return value the caller must place into
//! the HttpOnly cookie or the QR URL. Only SHA-256 hex hashes ever touch the
//! database, and every row is revocable by hard DELETE.

use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::RngCore;
use rusqlite::{params, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{Store, StoreError};

pub(crate) const SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000; // 12 h absolute
pub(crate) const RECOVERY_TTL_MS: i64 = 300 * 1000; // single-use pass, 5 minutes
const PASSCODE_KEY: &str = "admin_passcode_hash";

// ---------------------------------------------------------------------------
// Primitives
// ---------------------------------------------------------------------------

/// SHA-256 over the given bytes, lowercase hex (64 chars).
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Strict lowercase UUIDv7 id (externally visible rows).
pub(crate) fn new_id() -> String {
    Uuid::now_v7().to_string()
}

/// Fresh 63-bit non-negative tournament seed from the OS CSPRNG.
pub(crate) fn new_seed() -> u64 {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    u64::from_be_bytes(bytes) & 0x7fff_ffff_ffff_ffff
}

fn random_base64url(byte_len: usize) -> String {
    let mut buffer = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut buffer);
    URL_SAFE_NO_PAD.encode(buffer)
}

/// 256-bit CSPRNG session token, base64url without padding (43 chars).
pub(crate) fn new_session_token() -> String {
    random_base64url(32)
}

/// 192-bit single-use recovery/pass code, base64url (32 chars).
pub(crate) fn new_recovery_code() -> String {
    random_base64url(24)
}

pub(crate) fn is_unique_violation(err: &rusqlite::Error) -> bool {
    matches!(
        err,
        rusqlite::Error::SqliteFailure(ffi, _)
            if ffi.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

// ---------------------------------------------------------------------------
// Shared row writers (used by ops.rs and regulars.rs inside their transactions)
// ---------------------------------------------------------------------------

/// Mint a 256-bit participant session token; only its SHA-256 hash is stored
/// with a 12 h expiry. Returns the raw token exactly once.
pub(crate) fn insert_participant_session(
    tx: &Transaction,
    tournament_id: &str,
    participant_id: &str,
    now: i64,
) -> Result<String, StoreError> {
    let raw = new_session_token();
    tx.execute(
        "INSERT INTO participant_sessions
             (tournament_id, participant_id, token_hash, created_at, last_seen_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
        params![
            tournament_id,
            participant_id,
            sha256_hex(raw.as_bytes()),
            now,
            now + SESSION_TTL_MS
        ],
    )?;
    Ok(raw)
}

/// Mint a single-use 5-minute recovery/pass code for one participant. Any prior
/// unredeemed token for the participant is revoked (hard DELETE) first, and the
/// issue is audited. Returns the raw code exactly once.
pub(crate) fn mint_recovery_token_tx(
    tx: &Transaction,
    tournament_id: &str,
    participant_id: &str,
    now: i64,
) -> Result<String, StoreError> {
    tx.execute(
        "DELETE FROM recovery_tokens
         WHERE participant_id = ?1 AND tournament_id = ?2 AND redeemed_at IS NULL",
        params![participant_id, tournament_id],
    )?;
    let raw = new_recovery_code();
    tx.execute(
        "INSERT INTO recovery_tokens (id, tournament_id, participant_id, token_hash, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            new_id(),
            tournament_id,
            participant_id,
            sha256_hex(raw.as_bytes()),
            now,
            now + RECOVERY_TTL_MS
        ],
    )?;
    crate::ops::audit(
        tx,
        Some(tournament_id),
        now,
        "ORGANIZER",
        "RECOVERY_ISSUED",
        Some("participant"),
        Some(participant_id),
        None,
        &serde_json::json!({"recovery_ttl_ms": 300000}).to_string(),
    )?;
    Ok(raw)
}

// ---------------------------------------------------------------------------
// Admin passcode + admin sessions
// ---------------------------------------------------------------------------

/// Admin passcode bounds (brief + C14 + config.rs): 8..=128 printable ASCII.
pub const PASSCODE_MIN_CHARS: usize = 8;
pub const PASSCODE_MAX_CHARS: usize = 128;

fn passcode_is_valid(passcode: &str) -> bool {
    let len = passcode.chars().count();
    (PASSCODE_MIN_CHARS..=PASSCODE_MAX_CHARS).contains(&len)
        && passcode.chars().all(|c| c.is_ascii_graphic() || c == ' ')
}

fn hash_passcode(passcode: &str) -> Result<String, StoreError> {
    let salt = SaltString::generate(&mut OsRng);
    argon2::Argon2::default()
        .hash_password(passcode.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| StoreError::Hashing(err.to_string()))
}

/// Constant-time decision: does `passcode` match the stored PHC string?
fn verify_hash(passcode: &str, stored: &str) -> Result<bool, StoreError> {
    let parsed = PasswordHash::new(stored).map_err(|err| StoreError::Hashing(err.to_string()))?;
    let ok = argon2::Argon2::default()
        .verify_password(passcode.as_bytes(), &parsed)
        .is_ok();
    Ok(u8::ct_eq(&(ok as u8), &1u8).into())
}

fn stored_passcode_hash(tx: &Transaction) -> Result<Option<String>, StoreError> {
    let row: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [PASSCODE_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(row)
}

impl Store {
    /// Set (or reset) the Argon2id organizer passcode; only the PHC hash is stored.
    /// SYSTEM actor (startup bootstrap / first run). Returns whether a change was
    /// applied. See [Self::set_admin_passcode_as] for the change semantics.
    pub fn set_admin_passcode(&self, passcode: &str) -> Result<bool, StoreError> {
        self.set_admin_passcode_as(passcode, "SYSTEM")
    }

    /// Set the organizer passcode as `actor_type` ("SYSTEM" bootstrap or
    /// "ORGANIZER" change). B9 / spec "Admin passcode": a passcode IDENTICAL to the
    /// stored one leaves the existing hash AND every admin session untouched. A
    /// different one (or no stored hash yet) is rehashed with Argon2id, upserted, and
    /// EVERY admin session is hard-deleted in the same transaction - plus one
    /// PASSCODE_CHANGED audit row - so no organizer cookie can survive a passcode
    /// change. Returns whether a change was applied.
    pub fn set_admin_passcode_as(
        &self,
        passcode: &str,
        actor_type: &str,
    ) -> Result<bool, StoreError> {
        if !passcode_is_valid(passcode) {
            return Err(StoreError::InvalidPasscode);
        }
        // Argon2 is deliberately run OUTSIDE the write transaction (it holds the
        // single connection); the transaction re-checks the stored hash it verified.
        let before = self.with_tx(|tx| stored_passcode_hash(tx))?;
        if let Some(stored) = &before {
            if verify_hash(passcode, stored)? {
                return Ok(false);
            }
        }
        let hash = hash_passcode(passcode)?;
        let now = self.now_ms();
        self.with_tx(|tx| {
            let current = stored_passcode_hash(tx)?;
            if current != before {
                // Another writer changed the hash meanwhile: only apply when it still
                // differs from the requested passcode.
                if let Some(stored) = &current {
                    if verify_hash(passcode, stored)? {
                        return Ok(false);
                    }
                }
            }
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![PASSCODE_KEY, hash, now],
            )?;
            let sessions = tx.execute("DELETE FROM admin_sessions", [])? as i64;
            crate::ops::audit(
                tx,
                None,
                now,
                actor_type,
                "PASSCODE_CHANGED",
                Some("app_settings"),
                Some(PASSCODE_KEY),
                None,
                &serde_json::json!({ "admin_sessions_deleted": sessions }).to_string(),
            )?;
            Ok(true)
        })
    }

    /// Constant-time passcode verification: Argon2id verification plus a
    /// subtle-constant-time final decision on the result byte.
    pub fn verify_admin_passcode(&self, passcode: &str) -> Result<bool, StoreError> {
        let stored = self.with_tx(|tx| stored_passcode_hash(tx))?;
        let Some(stored) = stored else {
            return Ok(false);
        };
        verify_hash(passcode, &stored)
    }

    /// Verify the passcode and mint a 256-bit admin session (12 h absolute).
    /// Returns the raw cookie token exactly once.
    pub fn create_admin_session(&self, passcode: &str) -> Result<String, StoreError> {
        self.create_admin_session_rotating(passcode, None)
    }

    /// Same as [Self::create_admin_session], but when the caller already presents an
    /// admin cookie (`previous_token`) that session row is hard-deleted in the SAME
    /// transaction as the fresh mint, so a re-login ROTATES the session instead of
    /// accumulating live sessions (B9).
    pub fn create_admin_session_rotating(
        &self,
        passcode: &str,
        previous_token: Option<&str>,
    ) -> Result<String, StoreError> {
        if !self.verify_admin_passcode(passcode)? {
            return Err(StoreError::Unauthorized);
        }
        let raw = new_session_token();
        let hash = sha256_hex(raw.as_bytes());
        let previous_hash = previous_token.map(|token| sha256_hex(token.as_bytes()));
        let now = self.now_ms();
        self.with_tx(|tx| {
            if let Some(previous) = &previous_hash {
                tx.execute("DELETE FROM admin_sessions WHERE token_hash = ?1", [previous])?;
            }
            tx.execute(
                "INSERT INTO admin_sessions (token_hash, created_at, last_seen_at, expires_at)
                 VALUES (?1, ?2, ?2, ?3)",
                params![hash, now, now + SESSION_TTL_MS],
            )?;
            Ok(())
        })?;
        Ok(raw)
    }

    /// Resolve an admin session cookie token (hash lookup, non-revoked, non-expired).
    pub fn resolve_admin_session(&self, raw_token: &str) -> Result<(), StoreError> {
        let hash = sha256_hex(raw_token.as_bytes());
        let now = self.now_ms();
        self.with_tx(|tx| {
            let row: Option<i64> = tx
                .query_row(
                    "SELECT id FROM admin_sessions
                     WHERE token_hash = ?1 AND revoked_at IS NULL AND expires_at > ?2",
                    params![hash, now],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(id) = row else {
                return Err(StoreError::SessionInvalid);
            };
            tx.execute(
                "UPDATE admin_sessions SET last_seen_at = ?2 WHERE id = ?1",
                params![id, now],
            )?;
            Ok(())
        })
    }

    /// Revoke one admin session (logout): hard DELETE of the hash row.
    pub fn revoke_admin_session(&self, raw_token: &str) -> Result<(), StoreError> {
        let hash = sha256_hex(raw_token.as_bytes());
        self.with_tx(|tx| {
            tx.execute("DELETE FROM admin_sessions WHERE token_hash = ?1", [hash])?;
            Ok(())
        })
    }

    /// Rotate the passcode: verify the current one, rehash, and hard-delete every
    /// admin session so all organizer cookies die at commit.
    pub fn change_admin_passcode(&self, current: &str, next: &str) -> Result<(), StoreError> {
        if !passcode_is_valid(next) {
            return Err(StoreError::InvalidPasscode);
        }
        if !self.verify_admin_passcode(current)? {
            return Err(StoreError::Unauthorized);
        }
        let hash = hash_passcode(next)?;
        let now = self.now_ms();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                params![PASSCODE_KEY, hash, now],
            )?;
            tx.execute("DELETE FROM admin_sessions", [])?;
            crate::ops::audit(
                tx,
                None,
                now,
                "ORGANIZER",
                "PASSCODE_CHANGED",
                Some("app_settings"),
                Some(PASSCODE_KEY),
                None,
                "{}",
            )?;
            Ok(())
        })
    }
}
