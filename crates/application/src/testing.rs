//! In-memory fakes of the ports, for unit tests of the use cases.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::NaiveDate;
use larder_domain::{Id, PantryItem, Recipe, ShoppingItem};

use crate::error::{AppError, AppResult};
use crate::ports::*;
use crate::reminders::PlannedReminder;
use crate::settings::{Session, Settings};

pub fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
}

pub struct FixedClock(pub NaiveDate);

impl Clock for FixedClock {
    fn today(&self) -> NaiveDate {
        self.0
    }
}

pub trait HasId {
    fn id(&self) -> Id;
}
impl HasId for PantryItem {
    fn id(&self) -> Id {
        self.id
    }
}
impl HasId for ShoppingItem {
    fn id(&self) -> Id {
        self.id
    }
}
impl HasId for Recipe {
    fn id(&self) -> Id {
        self.id
    }
}

pub struct MemRepo<T>(Mutex<Vec<T>>);

impl<T> Default for MemRepo<T> {
    fn default() -> Self {
        Self(Mutex::new(Vec::new()))
    }
}

impl<T: HasId + Clone + Send> Repository<T> for MemRepo<T> {
    fn list(&self) -> AppResult<Vec<T>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn get(&self, id: Id) -> AppResult<Option<T>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.id() == id)
            .cloned())
    }
    fn save(&self, entity: &T) -> AppResult<()> {
        let mut all = self.0.lock().unwrap();
        match all.iter_mut().find(|e| e.id() == entity.id()) {
            Some(slot) => *slot = entity.clone(),
            None => all.push(entity.clone()),
        }
        Ok(())
    }
    fn delete(&self, id: Id) -> AppResult<()> {
        self.0.lock().unwrap().retain(|e| e.id() != id);
        Ok(())
    }
}

#[derive(Default)]
pub struct MemSettings(Mutex<Settings>);

impl SettingsRepository for MemSettings {
    fn load(&self) -> AppResult<Settings> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, settings: &Settings) -> AppResult<()> {
        *self.0.lock().unwrap() = settings.clone();
        Ok(())
    }
}

#[derive(Default)]
pub struct RecordingNotifier {
    sent: Mutex<Vec<(String, String)>>,
    failing: Mutex<bool>,
}

impl RecordingNotifier {
    pub fn failing() -> Self {
        let n = Self::default();
        n.set_failing(true);
        n
    }
    pub fn set_failing(&self, failing: bool) {
        *self.failing.lock().unwrap() = failing;
    }
    pub fn sent(&self) -> Vec<(String, String)> {
        self.sent.lock().unwrap().clone()
    }
}

impl Notifier for RecordingNotifier {
    fn notify(&self, title: &str, body: &str) -> AppResult<()> {
        if *self.failing.lock().unwrap() {
            return Err(AppError::Storage("notifications unavailable".into()));
        }
        self.sent.lock().unwrap().push((title.into(), body.into()));
        Ok(())
    }
}

/// Remembers the last plan it was given.
#[derive(Default)]
pub struct RecordingScheduler(Mutex<Option<Vec<PlannedReminder>>>);

impl RecordingScheduler {
    pub fn last(&self) -> Option<Vec<PlannedReminder>> {
        self.0.lock().unwrap().clone()
    }
}

impl ReminderScheduler for RecordingScheduler {
    fn schedule(&self, plan: &[PlannedReminder]) -> AppResult<()> {
        *self.0.lock().unwrap() = Some(plan.to_vec());
        Ok(())
    }
}

/// Online catalogue returning canned results; also its own selector.
#[derive(Default)]
pub struct FakeCatalog {
    results: Mutex<Vec<Recipe>>,
    error: Mutex<Option<AppError>>,
    queries: Mutex<Vec<CatalogQuery>>,
}

impl FakeCatalog {
    pub fn set_results(&self, recipes: Vec<Recipe>) {
        *self.results.lock().unwrap() = recipes;
    }
    pub fn fail_with(&self, error: AppError) {
        *self.error.lock().unwrap() = Some(error);
    }
    pub fn queries(&self) -> Vec<CatalogQuery> {
        self.queries.lock().unwrap().clone()
    }
}

#[async_trait]
impl RecipeCatalog for FakeCatalog {
    async fn search(&self, query: &CatalogQuery) -> AppResult<Vec<Recipe>> {
        self.queries.lock().unwrap().push(query.clone());
        if let Some(e) = self.error.lock().unwrap().clone() {
            return Err(e);
        }
        Ok(self.results.lock().unwrap().clone())
    }
}

struct SharedCatalog(Arc<FakeCatalog>);

#[async_trait]
impl RecipeCatalog for SharedCatalog {
    async fn search(&self, query: &CatalogQuery) -> AppResult<Vec<Recipe>> {
        self.0.search(query).await
    }
}

impl CatalogSelector for Arc<FakeCatalog> {
    fn select(&self, _settings: &Settings) -> Arc<dyn RecipeCatalog> {
        Arc::new(SharedCatalog(self.clone()))
    }
}

#[derive(Default)]
pub struct MemSyncStore {
    pending: Mutex<Vec<SyncRecord>>,
    applied: Mutex<Vec<SyncRecord>>,
    cursor: Mutex<i64>,
    reset: Mutex<bool>,
}

impl MemSyncStore {
    pub fn add_pending(&self, record: SyncRecord) {
        self.pending.lock().unwrap().push(record);
    }
    pub fn applied(&self) -> Vec<SyncRecord> {
        self.applied.lock().unwrap().clone()
    }
    pub fn was_reset(&self) -> bool {
        *self.reset.lock().unwrap()
    }
    pub fn clear_reset_flag(&self) {
        *self.reset.lock().unwrap() = false;
    }
}

impl SyncStore for MemSyncStore {
    fn pending(&self) -> AppResult<Vec<SyncRecord>> {
        Ok(self.pending.lock().unwrap().clone())
    }
    fn mark_pushed(&self, records: &[SyncRecord]) -> AppResult<()> {
        self.pending
            .lock()
            .unwrap()
            .retain(|r| !records.contains(r));
        Ok(())
    }
    fn apply_remote(&self, records: &[SyncRecord]) -> AppResult<usize> {
        self.applied.lock().unwrap().extend_from_slice(records);
        Ok(records.len())
    }
    fn cursor(&self) -> AppResult<i64> {
        Ok(*self.cursor.lock().unwrap())
    }
    fn set_cursor(&self, cursor: i64) -> AppResult<()> {
        *self.cursor.lock().unwrap() = cursor;
        Ok(())
    }
    fn reset(&self) -> AppResult<()> {
        *self.reset.lock().unwrap() = true;
        *self.cursor.lock().unwrap() = 0;
        Ok(())
    }
}

/// A minimal household server: one household, sequence-numbered records.
pub struct FakeServer {
    users: Mutex<HashMap<String, String>>,
    household: Mutex<Option<Household>>,
    members: Mutex<Vec<String>>,
    records: Mutex<Vec<SyncRecord>>,
    page_size: Mutex<usize>,
    offline: Mutex<bool>,
    push_sizes: Mutex<Vec<usize>>,
    probed: Mutex<Vec<String>>,
    fingerprints: Mutex<Vec<Option<String>>>,
    logouts: Mutex<Vec<String>>,
    logouts_all: Mutex<Vec<String>>,
    revoked: Mutex<bool>,
}

impl Default for FakeServer {
    fn default() -> Self {
        Self {
            users: Mutex::default(),
            household: Mutex::default(),
            members: Mutex::default(),
            records: Mutex::default(),
            page_size: Mutex::new(1000),
            offline: Mutex::new(false),
            push_sizes: Mutex::default(),
            probed: Mutex::default(),
            fingerprints: Mutex::default(),
            logouts: Mutex::default(),
            logouts_all: Mutex::default(),
            revoked: Mutex::new(false),
        }
    }
}

impl FakeServer {
    pub fn stored(&self) -> Vec<SyncRecord> {
        self.records.lock().unwrap().clone()
    }
    pub fn push_sizes(&self) -> Vec<usize> {
        self.push_sizes.lock().unwrap().clone()
    }
    pub fn seed(&self, record: SyncRecord) {
        self.records.lock().unwrap().push(record);
    }
    pub fn set_page_size(&self, size: usize) {
        *self.page_size.lock().unwrap() = size;
    }
    pub fn go_offline(&self) {
        *self.offline.lock().unwrap() = true;
    }
    pub fn go_online(&self) {
        *self.offline.lock().unwrap() = false;
    }
    /// The server ends every session, as on expiry or revocation.
    pub fn revoke_tokens(&self) {
        *self.revoked.lock().unwrap() = true;
    }
    pub fn probed(&self) -> Vec<String> {
        self.probed.lock().unwrap().clone()
    }
    /// The pinned fingerprint of every authenticated request.
    pub fn fingerprints_seen(&self) -> Vec<Option<String>> {
        self.fingerprints.lock().unwrap().clone()
    }
    pub fn logouts(&self) -> Vec<String> {
        self.logouts.lock().unwrap().clone()
    }
    pub fn logouts_all(&self) -> Vec<String> {
        self.logouts_all.lock().unwrap().clone()
    }
    fn check_online(&self) -> AppResult<()> {
        if *self.offline.lock().unwrap() {
            Err(AppError::Network("server unreachable".into()))
        } else {
            Ok(())
        }
    }
    fn check_session(&self, session: &Session) -> AppResult<()> {
        self.check_online()?;
        self.fingerprints
            .lock()
            .unwrap()
            .push(session.server_fingerprint.clone());
        if *self.revoked.lock().unwrap() {
            Err(AppError::Unauthorized("sign in again".into()))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ServerGateway for FakeServer {
    async fn probe(&self, url: &str) -> AppResult<Probe> {
        self.check_online()?;
        self.probed.lock().unwrap().push(url.into());
        Ok(Probe::Unverified {
            fingerprint: "ab12".into(),
        })
    }
    async fn register(
        &self,
        _server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String> {
        self.check_online()?;
        let mut users = self.users.lock().unwrap();
        if users.contains_key(username) {
            return Err(AppError::Remote("username taken".into()));
        }
        users.insert(username.into(), password.into());
        Ok(format!("token-{username}"))
    }
    async fn login(
        &self,
        _server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String> {
        self.check_online()?;
        match self.users.lock().unwrap().get(username) {
            Some(p) if p == password => Ok(format!("token-{username}")),
            _ => Err(AppError::Unauthorized("wrong username or password".into())),
        }
    }
    async fn logout(&self, session: &Session) -> AppResult<()> {
        self.check_online()?;
        self.logouts.lock().unwrap().push(session.token.clone());
        Ok(())
    }
    async fn logout_all(&self, session: &Session) -> AppResult<()> {
        self.check_session(session)?;
        self.logouts_all.lock().unwrap().push(session.token.clone());
        Ok(())
    }
    async fn household(&self, session: &Session) -> AppResult<Option<Household>> {
        self.check_session(session)?;
        if self.members.lock().unwrap().contains(&session.username) {
            Ok(self.household.lock().unwrap().clone())
        } else {
            Ok(None)
        }
    }
    async fn create_household(&self, session: &Session, name: &str) -> AppResult<Household> {
        self.check_session(session)?;
        let household = Household {
            name: name.into(),
            invite_code: "INVITE1".into(),
        };
        *self.household.lock().unwrap() = Some(household.clone());
        self.members.lock().unwrap().push(session.username.clone());
        Ok(household)
    }
    async fn join_household(&self, session: &Session, invite_code: &str) -> AppResult<Household> {
        self.check_session(session)?;
        match self.household.lock().unwrap().clone() {
            Some(h) if h.invite_code == invite_code => {
                self.members.lock().unwrap().push(session.username.clone());
                Ok(h)
            }
            _ => Err(AppError::Remote("unknown invite code".into())),
        }
    }
    async fn push(&self, session: &Session, records: &[SyncRecord]) -> AppResult<()> {
        self.check_session(session)?;
        self.push_sizes.lock().unwrap().push(records.len());
        self.records.lock().unwrap().extend_from_slice(records);
        Ok(())
    }
    async fn pull(&self, session: &Session, cursor: i64) -> AppResult<PullResult> {
        self.check_session(session)?;
        let all = self.records.lock().unwrap();
        let size = *self.page_size.lock().unwrap();
        let start = (cursor as usize).min(all.len());
        let end = (start + size).min(all.len());
        Ok(PullResult {
            records: all[start..end].to_vec(),
            cursor: end as i64,
        })
    }
}
