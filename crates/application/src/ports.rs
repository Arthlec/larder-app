//! Interfaces the use cases depend on. Implemented in the infrastructure
//! crate (and by in-memory fakes in tests).

use std::sync::Arc;

use async_trait::async_trait;
use chrono::NaiveDate;
use larder_domain::{DietProfile, Id, PantryItem, Recipe, ShoppingItem};

use crate::error::AppResult;
use crate::settings::{Session, Settings};

/// Local persistence of one kind of entity.
pub trait Repository<T>: Send + Sync {
    fn list(&self) -> AppResult<Vec<T>>;
    fn get(&self, id: Id) -> AppResult<Option<T>>;
    /// Inserts or replaces.
    fn save(&self, entity: &T) -> AppResult<()>;
    /// Deleting something that does not exist is not an error.
    fn delete(&self, id: Id) -> AppResult<()>;
}

pub type PantryRepository = dyn Repository<PantryItem>;
pub type ShoppingRepository = dyn Repository<ShoppingItem>;
/// Offline recipes only (own and favourites).
pub type RecipeRepository = dyn Repository<Recipe>;

pub trait SettingsRepository: Send + Sync {
    fn load(&self) -> AppResult<Settings>;
    fn save(&self, settings: &Settings) -> AppResult<()>;
}

pub trait Clock: Send + Sync {
    fn today(&self) -> NaiveDate;
}

/// Shows a notification to the user.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str) -> AppResult<()>;
}

/// Delivers planned reminders later, even when the app is closed (Android).
/// Each call replaces the previous plan.
pub trait ReminderScheduler: Send + Sync {
    fn schedule(&self, plan: &[crate::reminders::PlannedReminder]) -> AppResult<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogQuery {
    /// Ingredient names in stock, most urgent (closest to expiry) first.
    pub ingredients: Vec<String>,
    pub profile: DietProfile,
}

/// An online source of recipes.
#[async_trait]
pub trait RecipeCatalog: Send + Sync {
    /// Candidate recipes for the query, all with `RecipeSource::Online`.
    /// Ranking is not the catalogue's job; the domain matcher does it.
    async fn search(&self, query: &CatalogQuery) -> AppResult<Vec<Recipe>>;
}

/// Picks the online catalogue matching the user's settings (provider, key).
pub trait CatalogSelector: Send + Sync {
    fn select(&self, settings: &Settings) -> Arc<dyn RecipeCatalog>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityKind {
    PantryItem,
    ShoppingItem,
    Recipe,
}

/// One row as exchanged with the sync server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRecord {
    pub kind: EntityKind,
    pub id: Id,
    /// Milliseconds since the Unix epoch of the last local modification.
    pub updated_at: i64,
    pub deleted: bool,
    /// The entity as JSON; empty for a deletion.
    pub payload: String,
}

/// Local side of sync: what changed here, and applying what changed elsewhere.
pub trait SyncStore: Send + Sync {
    /// Rows modified locally and not yet acknowledged by the server.
    fn pending(&self) -> AppResult<Vec<SyncRecord>>;
    /// Called once the server has answered a push of `sent`. Each row
    /// still as it was sent stops being pending, and where the server
    /// answered with a version of its own (`superseded`), the row becomes
    /// that version whatever its date: the server has spoken, and no pull
    /// would bring that version again. A row edited since it was sent is
    /// left alone and stays pending.
    fn mark_pushed(&self, sent: &[SyncRecord], superseded: &[SyncRecord]) -> AppResult<Applied>;
    /// Applies remote rows, last write wins, and records `cursor` as the
    /// place to pull from next: both or neither.
    fn apply_remote(&self, records: &[SyncRecord], cursor: i64) -> AppResult<Applied>;
    fn cursor(&self) -> AppResult<i64>;
    /// The name of the server database the cursor belongs to, once known.
    fn generation(&self) -> AppResult<Option<String>>;
    fn set_generation(&self, generation: &str) -> AppResult<()>;
    /// Marks every row as pending, rewinds the cursor and forgets the
    /// generation. Used when joining a household, so that existing local
    /// data is uploaded, and when the server turns out to be another
    /// database than the one synced with before.
    fn reset(&self) -> AppResult<()>;
}

/// What became of a list of records from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Applied {
    /// How many changed local data.
    pub changed: usize,
    /// How many this version of the app cannot read (written by a newer
    /// one) and left aside.
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PushResult {
    /// Records the server stored as sent.
    pub accepted: usize,
    /// The server's version of each of the others.
    pub superseded: Vec<SyncRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Household {
    pub name: String,
    pub invite_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullResult {
    pub records: Vec<SyncRecord>,
    pub cursor: i64,
    /// Names the server's database; empty from a server that does not say.
    pub generation: String,
    /// The highest change number the server has given out.
    pub latest: i64,
}

/// Where the server is and which certificate to expect from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress {
    /// `https://host:port`, without a trailing slash.
    pub url: String,
    /// Pinned SHA-256 of the certificate, lowercase hex. `None` to require a
    /// certificate from a public authority instead.
    pub fingerprint: Option<String>,
}

impl ServerAddress {
    pub fn of(session: &Session) -> Self {
        Self {
            url: session.server_url.clone(),
            fingerprint: session.server_fingerprint.clone(),
        }
    }
}

/// What the first look at a server's certificate found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// A public certificate authority vouches for it: nothing to confirm.
    Trusted,
    /// Self-signed (or otherwise unknown): the user must compare this
    /// fingerprint (SHA-256, lowercase hex) with the one the server shows.
    Unverified { fingerprint: String },
}

/// The household sync server.
#[async_trait]
pub trait ServerGateway: Send + Sync {
    /// Looks at the server's certificate without sending anything.
    async fn probe(&self, url: &str) -> AppResult<Probe>;
    /// Both return a session token.
    async fn register(
        &self,
        server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String>;
    async fn login(
        &self,
        server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String>;
    /// Ends this session on the server.
    async fn logout(&self, session: &Session) -> AppResult<()>;
    /// Ends every session of the account, on every device.
    async fn logout_all(&self, session: &Session) -> AppResult<()>;
    async fn household(&self, session: &Session) -> AppResult<Option<Household>>;
    async fn create_household(&self, session: &Session, name: &str) -> AppResult<Household>;
    async fn join_household(&self, session: &Session, invite_code: &str) -> AppResult<Household>;
    async fn push(&self, session: &Session, records: &[SyncRecord]) -> AppResult<PushResult>;
    async fn pull(&self, session: &Session, cursor: i64) -> AppResult<PullResult>;
}
