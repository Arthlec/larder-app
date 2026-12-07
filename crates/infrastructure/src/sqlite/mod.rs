//! SQLite persistence.
//!
//! Every synced table carries three bookkeeping columns next to the entity's
//! own columns:
//!
//! - `updated_at`: when the row was last modified (ms since epoch),
//! - `deleted`: tombstone, so deletions can be synced,
//! - `dirty`: modified locally and not yet accepted by the server.
//!
//! The application layer never sees them; they exist only to implement the
//! `SyncStore` port.

mod entities;
mod migrations;
mod sync;

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use larder_application::error::{AppError, AppResult};
use larder_application::ports::{Repository, SettingsRepository};
use larder_application::settings::Settings;
use larder_domain::Id;
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

pub(crate) use entities::Stored;
pub use sync::SqliteSyncStore;

pub(crate) fn storage(e: impl std::fmt::Display) -> AppError {
    AppError::Storage(e.to_string())
}

type NowMs = Arc<dyn Fn() -> i64 + Send + Sync>;

fn system_now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

enum OpenError {
    /// Wrong key, or not an encrypted Larder database.
    Unreadable,
    Failed(AppError),
}
use OpenError::{Failed, Unreadable};

/// Only the owner may read the file. Defence in depth: it is encrypted, and
/// on Android the app's directory is private anyway.
fn restrict_to_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// One SQLite connection shared by all repositories.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    now_ms: NowMs,
}

/// The 256-bit key the database file is encrypted with (SQLCipher, raw
/// key: no password derivation, since the key is already random).
#[derive(Clone, PartialEq, Eq)]
pub struct DatabaseKey([u8; 32]);

impl DatabaseKey {
    pub fn generate() -> AppResult<Self> {
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(storage)?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(hex: &str) -> AppResult<Self> {
        let hex = hex.trim();
        let invalid = || AppError::Storage("the stored database key is malformed".into());
        if hex.len() != 64 || !hex.is_ascii() {
            return Err(invalid());
        }
        let mut bytes = [0u8; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        Ok(Self(bytes))
    }
}

impl std::fmt::Debug for DatabaseKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never in logs.
        f.write_str("DatabaseKey(..)")
    }
}

/// What [`Database::open_or_set_aside`] had to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The existing file (or a new one) opened with the key.
    Normally,
    /// The file could not be read with this key (an old unencrypted file, a
    /// file copied from another device, a lost key). It was renamed to this
    /// path and an empty database created.
    SetAside(PathBuf),
}

/// `larder.db.unreadable-<unix seconds>`, with a counter when taken: a file
/// set aside earlier is never replaced, it may be the only copy of the data.
fn free_aside_path(path: &Path) -> PathBuf {
    let seconds = (system_now_ms() / 1000).to_string();
    let mut suffix = seconds.clone();
    let mut attempt = 1;
    loop {
        let mut aside = path.as_os_str().to_owned();
        aside.push(format!(".unreadable-{suffix}"));
        let aside = PathBuf::from(aside);
        if !aside.exists() {
            return aside;
        }
        attempt += 1;
        suffix = format!("{seconds}-{attempt}");
    }
}

impl Database {
    /// Opens (creating if needed) the encrypted database file.
    pub fn open(path: &Path, key: &DatabaseKey) -> AppResult<Self> {
        match Self::try_open(path, key) {
            Ok(db) => Ok(db),
            Err(Unreadable) => Err(AppError::Storage(
                "the database cannot be read with this key".into(),
            )),
            Err(Failed(e)) => Err(e),
        }
    }

    /// Like [`Self::open`], but a file the key cannot read is set aside and
    /// replaced by an empty database, so the app still starts. Its data comes
    /// back from the household server after signing in again.
    pub fn open_or_set_aside(path: &Path, key: &DatabaseKey) -> AppResult<(Self, Opened)> {
        match Self::try_open(path, key) {
            Ok(db) => Ok((db, Opened::Normally)),
            Err(Failed(e)) => Err(e),
            Err(Unreadable) => {
                let aside = free_aside_path(path);
                std::fs::rename(path, &aside).map_err(storage)?;
                for suffix in ["-wal", "-shm", "-journal"] {
                    let mut extra = path.as_os_str().to_owned();
                    extra.push(suffix);
                    let _ = std::fs::remove_file(PathBuf::from(extra));
                }
                let db = Self::open(path, key)?;
                Ok((db, Opened::SetAside(aside)))
            }
        }
    }

    fn try_open(path: &Path, key: &DatabaseKey) -> Result<Self, OpenError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Failed(storage(e)))?;
        }
        let conn = Connection::open(path).map_err(|e| Failed(storage(e)))?;
        // Must be the first statement on the connection.
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.to_hex()))
            .map_err(|e| Failed(storage(e)))?;
        // The key is only checked when the file is first read.
        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())) {
            Ok(()) => {}
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase => {
                return Err(Unreadable);
            }
            Err(e) => return Err(Failed(storage(e))),
        }
        restrict_to_owner(path);
        Self::init(conn).map_err(Failed)
    }

    pub fn in_memory() -> AppResult<Self> {
        Self::init(Connection::open_in_memory().map_err(storage)?)
    }

    fn init(mut conn: Connection) -> AppResult<Self> {
        conn.pragma_update(None, "foreign_keys", true)
            .map_err(storage)?;
        migrations::migrate(&mut conn).map_err(storage)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            now_ms: Arc::new(system_now_ms),
        })
    }

    /// Replaces the time source. For tests.
    pub fn with_clock(mut self, now_ms: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.now_ms = Arc::new(now_ms);
        self
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        // A poisoned lock means another thread panicked mid-query; the
        // connection itself is still valid, so keep going.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn now_ms(&self) -> i64 {
        (self.now_ms)()
    }

    pub fn pantry(&self) -> SqliteRepo<larder_domain::PantryItem> {
        SqliteRepo::new(self.clone())
    }

    pub fn shopping(&self) -> SqliteRepo<larder_domain::ShoppingItem> {
        SqliteRepo::new(self.clone())
    }

    pub fn recipes(&self) -> SqliteRepo<larder_domain::Recipe> {
        SqliteRepo::new(self.clone())
    }

    pub fn settings(&self) -> SqliteSettings {
        SqliteSettings { db: self.clone() }
    }

    pub fn sync_store(&self) -> SqliteSyncStore {
        SqliteSyncStore::new(self.clone())
    }

    pub(crate) fn kv_get(&self, key: &str) -> AppResult<Option<String>> {
        self.conn()
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |r| r.get(0))
            .optional()
            .map_err(storage)
    }

    pub(crate) fn kv_set(&self, key: &str, value: &str) -> AppResult<()> {
        self.conn()
            .execute(
                "INSERT INTO kv(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(storage)
    }

    /// Cached HTTP body, if younger than `max_age_ms`.
    pub(crate) fn cache_get(&self, key: &str, max_age_ms: i64) -> AppResult<Option<String>> {
        let oldest = self.now_ms() - max_age_ms;
        self.conn()
            .query_row(
                "SELECT body FROM http_cache WHERE key = ?1 AND fetched_at >= ?2",
                params![key, oldest],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)
    }

    /// Stores a response and drops those older than `max_age_ms`, which
    /// `cache_get` would no longer serve: the table stays as small as a
    /// day's searches.
    pub(crate) fn cache_put(&self, key: &str, body: &str, max_age_ms: i64) -> AppResult<()> {
        let now = self.now_ms();
        let conn = self.conn();
        conn.execute(
            "DELETE FROM http_cache WHERE fetched_at < ?1",
            params![now - max_age_ms],
        )
        .map_err(storage)?;
        conn
            .execute(
                "INSERT INTO http_cache(key, body, fetched_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET body = excluded.body, fetched_at = excluded.fetched_at",
                params![key, body, now],
            )
            .map(|_| ())
            .map_err(storage)
    }
}

/// `Repository` over one synced table.
pub struct SqliteRepo<T> {
    db: Database,
    _entity: PhantomData<fn() -> T>,
}

impl<T> SqliteRepo<T> {
    fn new(db: Database) -> Self {
        Self {
            db,
            _entity: PhantomData,
        }
    }
}

impl<T: Stored> Repository<T> for SqliteRepo<T> {
    fn list(&self) -> AppResult<Vec<T>> {
        T::load_all(&self.db.conn()).map_err(storage)
    }

    fn get(&self, id: Id) -> AppResult<Option<T>> {
        T::load(&self.db.conn(), id).map_err(storage)
    }

    fn save(&self, entity: &T) -> AppResult<()> {
        let now = self.db.now_ms();
        let mut conn = self.db.conn();
        let tx = conn.transaction().map_err(storage)?;
        entity.upsert(&tx, now, true).map_err(storage)?;
        tx.commit().map_err(storage)
    }

    fn delete(&self, id: Id) -> AppResult<()> {
        let now = self.db.now_ms();
        // Soft delete: the tombstone is what gets synced.
        self.db
            .conn()
            .execute(
                &format!(
                    "UPDATE {} SET deleted = 1, dirty = 1,
                        updated_at = MAX(?2, updated_at + 1)
                     WHERE id = ?1 AND deleted = 0",
                    T::TABLE
                ),
                params![id.to_string(), now],
            )
            .map(|_| ())
            .map_err(storage)
    }
}

pub struct SqliteSettings {
    db: Database,
}

impl SettingsRepository for SqliteSettings {
    fn load(&self) -> AppResult<Settings> {
        match self.db.kv_get("settings")? {
            Some(json) => serde_json::from_str(&json).map_err(storage),
            None => Ok(Settings::default()),
        }
    }

    fn save(&self, settings: &Settings) -> AppResult<()> {
        let json = serde_json::to_string(settings).map_err(storage)?;
        self.db.kv_set("settings", &json)
    }
}

#[cfg(test)]
mod tests;
