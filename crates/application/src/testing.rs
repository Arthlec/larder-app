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

/// What [`MemSyncStore`] takes for a payload written by a newer app.
pub const UNREADABLE: &str = "from a newer app";

/// The synced rows of a device, with the rules of the real store: last
/// write wins on pull, a row edited since it was sent stays pending.
#[derive(Default)]
pub struct MemSyncStore {
    /// Each row and whether it is pending.
    rows: Mutex<Vec<(SyncRecord, bool)>>,
    cursor: Mutex<i64>,
    generation: Mutex<Option<String>>,
    reset: Mutex<bool>,
}

impl MemSyncStore {
    /// A local edit: the row becomes `record` and is pending.
    pub fn add_pending(&self, record: SyncRecord) {
        let mut rows = self.rows.lock().unwrap();
        rows.retain(|(r, _)| (r.kind, r.id) != (record.kind, record.id));
        rows.push((record, true));
    }
    /// Rows that are not pending.
    pub fn applied(&self) -> Vec<SyncRecord> {
        let rows = self.rows.lock().unwrap();
        rows.iter()
            .filter(|(_, d)| !d)
            .map(|(r, _)| r.clone())
            .collect()
    }
    pub fn rows(&self) -> Vec<SyncRecord> {
        let rows = self.rows.lock().unwrap();
        rows.iter().map(|(r, _)| r.clone()).collect()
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
        let rows = self.rows.lock().unwrap();
        Ok(rows
            .iter()
            .filter(|(_, d)| *d)
            .map(|(r, _)| r.clone())
            .collect())
    }
    fn mark_pushed(&self, sent: &[SyncRecord], superseded: &[SyncRecord]) -> AppResult<Applied> {
        let mut applied = Applied::default();
        for (row, dirty) in self.rows.lock().unwrap().iter_mut() {
            if !sent.contains(row) {
                continue;
            }
            *dirty = false;
            let theirs = superseded
                .iter()
                .find(|r| (r.kind, r.id) == (row.kind, row.id));
            match theirs {
                Some(theirs) if theirs.payload == UNREADABLE => applied.skipped += 1,
                Some(theirs) if theirs != row => {
                    *row = theirs.clone();
                    applied.changed += 1;
                }
                _ => {}
            }
        }
        Ok(applied)
    }
    fn apply_remote(&self, records: &[SyncRecord], cursor: i64) -> AppResult<Applied> {
        let mut rows = self.rows.lock().unwrap();
        let mut applied = Applied::default();
        for record in records {
            if record.payload == UNREADABLE {
                applied.skipped += 1;
                continue;
            }
            let local = rows
                .iter()
                .position(|(r, _)| (r.kind, r.id) == (record.kind, record.id));
            match local {
                Some(i) if rows[i].0.updated_at >= record.updated_at => continue,
                Some(i) => rows[i] = (record.clone(), false),
                None => rows.push((record.clone(), false)),
            }
            applied.changed += 1;
        }
        *self.cursor.lock().unwrap() = cursor;
        Ok(applied)
    }
    fn cursor(&self) -> AppResult<i64> {
        Ok(*self.cursor.lock().unwrap())
    }
    fn generation(&self) -> AppResult<Option<String>> {
        Ok(self.generation.lock().unwrap().clone())
    }
    fn set_generation(&self, generation: &str) -> AppResult<()> {
        *self.generation.lock().unwrap() = Some(generation.into());
        Ok(())
    }
    fn reset(&self) -> AppResult<()> {
        for (_, dirty) in self.rows.lock().unwrap().iter_mut() {
            *dirty = true;
        }
        *self.reset.lock().unwrap() = true;
        *self.cursor.lock().unwrap() = 0;
        *self.generation.lock().unwrap() = None;
        Ok(())
    }
}

/// A minimal household server: one household, and records kept by the
/// rules of the real one (the newest version of each wins and gets the
/// next change number; a push is told what it lost against).
pub struct FakeServer {
    users: Mutex<HashMap<String, String>>,
    household: Mutex<Option<Household>>,
    members: Mutex<Vec<String>>,
    /// Change number and record, one per (kind, id).
    records: Mutex<Vec<(i64, SyncRecord)>>,
    latest: Mutex<i64>,
    generation: Mutex<String>,
    failing_pushes: Mutex<bool>,
    me_broken: Mutex<bool>,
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
            latest: Mutex::new(0),
            generation: Mutex::new("first".into()),
            failing_pushes: Mutex::new(false),
            me_broken: Mutex::new(false),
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
        let mut records = self.records.lock().unwrap().clone();
        records.sort_by_key(|(seq, _)| *seq);
        records.into_iter().map(|(_, r)| r).collect()
    }
    /// Stores `record` if it is newer than the stored version. Returns
    /// that version otherwise.
    fn store(&self, record: &SyncRecord) -> Option<SyncRecord> {
        let mut records = self.records.lock().unwrap();
        let existing = records
            .iter()
            .position(|(_, r)| (r.kind, r.id) == (record.kind, record.id));
        if let Some(i) = existing {
            if records[i].1.updated_at >= record.updated_at {
                return Some(records[i].1.clone());
            }
            records.remove(i);
        }
        let mut latest = self.latest.lock().unwrap();
        *latest += 1;
        records.push((*latest, record.clone()));
        None
    }
    /// The server goes back to an empty backup, as a restore would.
    pub fn restore_empty_backup(&self) {
        self.records.lock().unwrap().clear();
        *self.latest.lock().unwrap() = 0;
        *self.generation.lock().unwrap() = "restored".into();
    }
    /// Pushes are refused from now on; everything else works.
    pub fn refuse_pushes(&self) {
        *self.failing_pushes.lock().unwrap() = true;
    }
    /// The account joins the household without this device knowing: from
    /// another device, or in a request whose answer was lost.
    pub fn join_behind_the_back_of(&self, username: &str) {
        *self.household.lock().unwrap() = Some(Household {
            name: "Home".into(),
            invite_code: "INVITE1".into(),
        });
        self.members.lock().unwrap().push(username.into());
    }
    /// `/me` fails from now on; everything else works.
    pub fn break_me(&self) {
        *self.me_broken.lock().unwrap() = true;
    }
    pub fn push_sizes(&self) -> Vec<usize> {
        self.push_sizes.lock().unwrap().clone()
    }
    /// A change made by another device.
    pub fn seed(&self, record: SyncRecord) {
        self.store(&record);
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
        if *self.me_broken.lock().unwrap() {
            return Err(AppError::Remote("server error".into()));
        }
        if self.members.lock().unwrap().contains(&session.username) {
            Ok(self.household.lock().unwrap().clone())
        } else {
            Ok(None)
        }
    }
    async fn create_household(&self, session: &Session, name: &str) -> AppResult<Household> {
        self.check_session(session)?;
        if self.members.lock().unwrap().contains(&session.username) {
            return Err(AppError::Conflict("already in a household".into()));
        }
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
        if self.members.lock().unwrap().contains(&session.username) {
            return Err(AppError::Conflict("already in a household".into()));
        }
        match self.household.lock().unwrap().clone() {
            Some(h) if h.invite_code == invite_code => {
                self.members.lock().unwrap().push(session.username.clone());
                Ok(h)
            }
            _ => Err(AppError::Remote("unknown invite code".into())),
        }
    }
    async fn push(&self, session: &Session, records: &[SyncRecord]) -> AppResult<PushResult> {
        self.check_session(session)?;
        if *self.failing_pushes.lock().unwrap() {
            return Err(AppError::Remote("push refused".into()));
        }
        self.push_sizes.lock().unwrap().push(records.len());
        let superseded: Vec<SyncRecord> = records.iter().filter_map(|r| self.store(r)).collect();
        Ok(PushResult {
            accepted: records.len() - superseded.len(),
            superseded,
        })
    }
    async fn pull(&self, session: &Session, cursor: i64) -> AppResult<PullResult> {
        self.check_session(session)?;
        let mut after: Vec<(i64, SyncRecord)> = self
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|(seq, _)| *seq > cursor)
            .cloned()
            .collect();
        after.sort_by_key(|(seq, _)| *seq);
        after.truncate(*self.page_size.lock().unwrap());
        Ok(PullResult {
            cursor: after.last().map_or(cursor, |(seq, _)| *seq),
            records: after.into_iter().map(|(_, r)| r).collect(),
            generation: self.generation.lock().unwrap().clone(),
            latest: *self.latest.lock().unwrap(),
        })
    }
}
