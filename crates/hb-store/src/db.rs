//! Connection lifecycle: PRAGMA hardening, checksum-verified embedded migrations,
//! the serialized connection + BEGIN IMMEDIATE transaction seam and the injectable
//! clock (spec 05 sections 0.7, 1.1, 1.2 and 8).

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::security::sha256_hex;
use crate::StoreError;

/// Embedded migrations as (version, filename, sql). The checksum recorded in
/// schema_migrations is SHA-256 over the embedded bytes; a mismatch on an
/// already-applied version refuses startup (fail-closed, spec 05 section 8).
const MIGRATIONS: &[(i64, &str, &str)] =
    &[(1, "0001_init.sql", include_str!("../migrations/0001_init.sql"))];

/// Injectable wall clock returning Unix epoch milliseconds UTC.
pub type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// The store handle. Safe to share across threads and tokio::task::spawn_blocking:
/// the single SQLite connection lives behind a Mutex (Wave 1 serialization policy,
/// spec 05 section 1.1) and the clock behind its own Mutex.
pub struct Store {
    pub(crate) conn: Mutex<Connection>,
    pub(crate) clock: Mutex<Clock>,
}

fn system_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock before the Unix epoch")
        .as_millis() as i64
}

impl Store {
    /// Open (creating if needed) a file-backed store with WAL + hardened PRAGMAs.
    /// A missing parent directory (e.g. the default `./data`) is created first so
    /// `Store::open("./data/homebracket.db")) works on a fresh machine (B16).
    pub fn open(path: impl AsRef<Path>) -> Result<Store, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|err| StoreError::Io(err.to_string()))?;
            }
        }
        let conn = Connection::open(path)?;
        Self::finish_open(conn, true)
    }

    /// Open a transient in-memory store (unit tests; WAL does not apply).
    pub fn open_in_memory() -> Result<Store, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::finish_open(conn, false)
    }

    fn finish_open(conn: Connection, file_db: bool) -> Result<Store, StoreError> {
        // foreign_keys is per connection and must be set outside any transaction.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        if file_db {
            // journal_mode is persistent; verify the header really took WAL.
            let mode: String =
                conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            if mode != "wal" {
                return Err(StoreError::PragmaFailed {
                    name: "journal_mode",
                    expected: "wal",
                    actual: mode,
                });
            }
        }
        let store = Store {
            conn: Mutex::new(conn),
            clock: Mutex::new(Box::new(system_now_ms)),
        };
        store.run_migrations()?;
        Ok(store)
    }

    fn run_migrations(&self) -> Result<(), StoreError> {
        let mut conn = self.conn.lock().expect("store connection mutex poisoned");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version    INTEGER PRIMARY KEY,
                name       TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 128),
                applied_at INTEGER NOT NULL,
                checksum   TEXT NOT NULL CHECK (length(checksum) = 64)
            );",
        )?;
        for &(version, name, sql) in MIGRATIONS {
            let checksum = sha256_hex(sql.as_bytes());
            let stored: Option<String> = conn
                .query_row(
                    "SELECT checksum FROM schema_migrations WHERE version = ?1",
                    [version],
                    |row| row.get(0),
                )
                .optional()?;
            match stored {
                Some(applied) if applied == checksum => {}
                Some(applied) => {
                    return Err(StoreError::MigrationTamper {
                        version,
                        expected: checksum,
                        actual: applied,
                    })
                }
                None => {
                    let now = self.now_ms();
                    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    tx.execute_batch(sql)?;
                    tx.execute(
                        "INSERT INTO schema_migrations (version, name, applied_at, checksum)
                         VALUES (?1, ?2, ?3, ?4)",
                        rusqlite::params![version, name, now, checksum],
                    )?;
                    tx.commit()?;
                }
            }
        }
        Ok(())
    }

    /// Read a PRAGMA value by static name (diagnostics and PRAGMA tests).
    /// PRAGMAs answer with TEXT or INTEGER depending on the setting, so the
    /// value is read dynamically and stringified.
    pub fn pragma(&self, name: &str) -> Result<String, StoreError> {
        use rusqlite::types::Value as SqlValue;
        let conn = self.conn.lock().expect("store connection mutex poisoned");
        let value: SqlValue = conn.query_row(&format!("PRAGMA {}", name), [], |row| row.get(0))?;
        Ok(match value {
            SqlValue::Text(text) => text,
            SqlValue::Integer(int) => int.to_string(),
            SqlValue::Real(float) => float.to_string(),
            SqlValue::Null => String::new(),
            SqlValue::Blob(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        })
    }

    /// Current store time in Unix epoch milliseconds UTC.
    pub fn now_ms(&self) -> i64 {
        (self.clock.lock().expect("clock mutex poisoned"))()
    }

    /// Test seam (spec 05 section 0.7): replace the clock so expiry and retention
    /// paths are testable without sleeping.
    pub fn set_clock(&self, clock: Clock) {
        *self.clock.lock().expect("clock mutex poisoned") = clock;
    }

    /// Run the closure inside one BEGIN IMMEDIATE transaction; any error rolls back
    /// the whole write (spec 05 section 5: every mutation is a single atomic tx).
    pub(crate) fn with_tx<T>(
        &self,
        f: impl FnOnce(&Transaction) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self.conn.lock().expect("store connection mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Atomically replace this store's live connection with `replacement`'s.
    /// Used by Demo Mode reset: a freshly seeded in-memory database is built off
    /// to the side and swapped in whole, so a failing seed can never leave the
    /// live store empty or partially written.
    pub fn swap_connection(&self, replacement: Store) {
        let new_conn = replacement
            .conn
            .into_inner()
            .expect("replacement store connection mutex poisoned");
        let mut guard = self
            .conn
            .lock()
            .expect("store connection mutex poisoned");
        *guard = new_conn;
    }

    /// Truncate the WAL after credential purges and Forget so deleted secrets and
    /// aliases do not linger in the WAL file (spec 05 sections 1.2 and 5.9).
    pub fn wal_checkpoint_truncate(&self) -> Result<(), StoreError> {
        let conn = self.conn.lock().expect("store connection mutex poisoned");
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}
