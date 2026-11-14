use std::sync::Arc;

use crate::error::{AppError, AppResult};
use crate::ports::{Household, ServerGateway, SettingsRepository, SyncStore};
use crate::settings::Session;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncReport {
    /// Local changes sent to the server.
    pub pushed: usize,
    /// Remote changes that modified local data.
    pub pulled: usize,
}

/// Records sent per push request.
const PUSH_BATCH: usize = 200;

/// Account, household and data sync with the household server.
#[derive(Clone)]
pub struct SyncService {
    store: Arc<dyn SyncStore>,
    gateway: Arc<dyn ServerGateway>,
    settings: Arc<dyn SettingsRepository>,
}

impl SyncService {
    pub fn new(
        store: Arc<dyn SyncStore>,
        gateway: Arc<dyn ServerGateway>,
        settings: Arc<dyn SettingsRepository>,
    ) -> Self {
        Self {
            store,
            gateway,
            settings,
        }
    }

    pub fn session(&self) -> AppResult<Option<Session>> {
        Ok(self.settings.load()?.session)
    }

    /// Signs in (or creates the account when `register` is set) and
    /// remembers the session.
    pub async fn sign_in(
        &self,
        server_url: &str,
        username: &str,
        password: &str,
        register: bool,
    ) -> AppResult<Session> {
        let url = server_url.trim().trim_end_matches('/').to_string();
        let username = username.trim().to_string();
        if url.is_empty() {
            return Err(AppError::NoServer);
        }
        let token = if register {
            self.gateway.register(&url, &username, password).await?
        } else {
            self.gateway.login(&url, &username, password).await?
        };
        let mut session = Session {
            server_url: url,
            username,
            token,
            household: None,
            invite_code: None,
        };
        let household = self.gateway.household(&session).await?;
        let joined = household.is_some();
        set_household(&mut session, household);
        self.save_session(Some(session.clone()))?;
        if joined {
            self.store.reset()?;
        }
        Ok(session)
    }

    pub fn sign_out(&self) -> AppResult<()> {
        self.save_session(None)
    }

    pub async fn create_household(&self, name: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let household = self.gateway.create_household(&session, name.trim()).await?;
        self.enter_household(&mut session, household)?;
        Ok(session)
    }

    pub async fn join_household(&self, invite_code: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let household = self
            .gateway
            .join_household(&session, invite_code.trim())
            .await?;
        self.enter_household(&mut session, household)?;
        Ok(session)
    }

    /// Sends local changes, then fetches and applies remote ones.
    pub async fn sync(&self) -> AppResult<SyncReport> {
        let session = self.require_session()?;
        if session.household.is_none() {
            return Err(AppError::Remote(
                "create or join a household before syncing".into(),
            ));
        }
        let pending = self.store.pending()?;
        // In batches, so a first sync of a large pantry stays under the
        // server's request limits; each accepted batch is recorded at once,
        // so a failure midway does not resend what already went through.
        for batch in pending.chunks(PUSH_BATCH) {
            self.gateway.push(&session, batch).await?;
            self.store.mark_pushed(batch)?;
        }
        let mut pulled = 0;
        let mut cursor = self.store.cursor()?;
        loop {
            let page = self.gateway.pull(&session, cursor).await?;
            if page.records.is_empty() {
                break;
            }
            pulled += self.store.apply_remote(&page.records)?;
            // Guard against a server that does not advance the cursor.
            if page.cursor <= cursor {
                break;
            }
            cursor = page.cursor;
            self.store.set_cursor(cursor)?;
        }
        Ok(SyncReport {
            pushed: pending.len(),
            pulled,
        })
    }

    fn require_session(&self) -> AppResult<Session> {
        self.session()?.ok_or(AppError::NotSignedIn)
    }

    fn enter_household(&self, session: &mut Session, household: Household) -> AppResult<()> {
        set_household(session, Some(household));
        self.save_session(Some(session.clone()))?;
        // Everything already on this device must reach the new household,
        // and everything the household has must be fetched from the start.
        self.store.reset()
    }

    fn save_session(&self, session: Option<Session>) -> AppResult<()> {
        let mut settings = self.settings.load()?;
        settings.session = session;
        self.settings.save(&settings)
    }
}

fn set_household(session: &mut Session, household: Option<Household>) {
    session.invite_code = household.as_ref().map(|h| h.invite_code.clone());
    session.household = household.map(|h| h.name);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{EntityKind, SyncRecord};
    use crate::testing::{FakeServer, MemSettings, MemSyncStore};

    struct Fixture {
        service: SyncService,
        store: Arc<MemSyncStore>,
        server: Arc<FakeServer>,
    }

    fn fixture() -> Fixture {
        let store = Arc::new(MemSyncStore::default());
        let server = Arc::new(FakeServer::default());
        Fixture {
            service: SyncService::new(
                store.clone(),
                server.clone(),
                Arc::new(MemSettings::default()),
            ),
            store,
            server,
        }
    }

    fn record(updated_at: i64) -> SyncRecord {
        SyncRecord {
            kind: EntityKind::PantryItem,
            id: larder_domain::new_id(),
            updated_at,
            deleted: false,
            payload: "{}".into(),
        }
    }

    async fn signed_in_with_household(f: &Fixture) {
        f.service
            .sign_in("http://home:8080/", " ana ", "pw", true)
            .await
            .unwrap();
        f.service.create_household("Home").await.unwrap();
        f.store.clear_reset_flag();
    }

    #[tokio::test]
    async fn sign_in_stores_session_with_clean_url_and_name() {
        let f = fixture();
        let session = f
            .service
            .sign_in("http://home:8080/", " ana ", "pw", true)
            .await
            .unwrap();
        assert_eq!(session.server_url, "http://home:8080");
        assert_eq!(session.username, "ana");
        assert_eq!(session.household, None);
        assert_eq!(f.service.session().unwrap(), Some(session));
    }

    #[tokio::test]
    async fn sign_in_requires_a_server_url() {
        let f = fixture();
        assert_eq!(
            f.service
                .sign_in("  ", "ana", "pw", false)
                .await
                .unwrap_err(),
            AppError::NoServer
        );
    }

    #[tokio::test]
    async fn wrong_password_does_not_create_a_session() {
        let f = fixture();
        f.service
            .sign_in("http://h", "ana", "pw", true)
            .await
            .unwrap();
        f.service.sign_out().unwrap();
        let err = f.service.sign_in("http://h", "ana", "nope", false).await;
        assert!(matches!(err, Err(AppError::Unauthorized(_))));
        assert_eq!(f.service.session().unwrap(), None);
    }

    #[tokio::test]
    async fn sign_in_to_account_with_household_restores_it_and_resets_sync() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.service.sign_out().unwrap();
        let session = f
            .service
            .sign_in("http://home:8080", "ana", "pw", false)
            .await
            .unwrap();
        assert_eq!(session.household.as_deref(), Some("Home"));
        assert!(f.store.was_reset());
    }

    #[tokio::test]
    async fn creating_household_records_invite_code_and_resets_sync() {
        let f = fixture();
        f.service
            .sign_in("http://h", "ana", "pw", true)
            .await
            .unwrap();
        let session = f.service.create_household(" Home ").await.unwrap();
        assert_eq!(session.household.as_deref(), Some("Home"));
        assert!(session.invite_code.is_some());
        assert!(f.store.was_reset());
    }

    #[tokio::test]
    async fn joining_with_bad_code_fails() {
        let f = fixture();
        f.service
            .sign_in("http://h", "ana", "pw", true)
            .await
            .unwrap();
        assert!(f.service.join_household("WRONG").await.is_err());
        assert_eq!(f.service.session().unwrap().unwrap().household, None);
    }

    #[tokio::test]
    async fn household_actions_require_sign_in() {
        let f = fixture();
        assert_eq!(
            f.service.create_household("Home").await.unwrap_err(),
            AppError::NotSignedIn
        );
        assert_eq!(f.service.sync().await.unwrap_err(), AppError::NotSignedIn);
    }

    #[tokio::test]
    async fn sync_without_household_is_refused() {
        let f = fixture();
        f.service
            .sign_in("http://h", "ana", "pw", true)
            .await
            .unwrap();
        assert!(matches!(f.service.sync().await, Err(AppError::Remote(_))));
    }

    #[tokio::test]
    async fn sync_pushes_pending_and_marks_them() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.store.add_pending(record(10));
        f.store.add_pending(record(11));
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.pushed, 2);
        assert_eq!(f.server.stored().len(), 2);
        assert!(f.store.pending().unwrap().is_empty());
    }

    #[tokio::test]
    async fn large_backlog_is_pushed_in_batches() {
        let f = fixture();
        signed_in_with_household(&f).await;
        for i in 0..(PUSH_BATCH as i64 * 2 + 1) {
            f.store.add_pending(record(i));
        }
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.pushed, PUSH_BATCH * 2 + 1);
        assert_eq!(f.server.push_sizes(), [PUSH_BATCH, PUSH_BATCH, 1]);
        assert!(f.store.pending().unwrap().is_empty());
    }

    #[tokio::test]
    async fn sync_pulls_all_pages_and_advances_cursor() {
        let f = fixture();
        signed_in_with_household(&f).await;
        for i in 0..5 {
            f.server.seed(record(i));
        }
        f.server.set_page_size(2);
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.pulled, 5);
        assert_eq!(f.store.applied().len(), 5);
        assert_eq!(f.store.cursor().unwrap(), 5);
        // Nothing new: a second sync applies nothing.
        assert_eq!(f.service.sync().await.unwrap(), SyncReport::default());
    }

    #[tokio::test]
    async fn failed_push_keeps_changes_pending() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.store.add_pending(record(10));
        f.server.go_offline();
        assert!(matches!(f.service.sync().await, Err(AppError::Network(_))));
        assert_eq!(f.store.pending().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sign_out_clears_session() {
        let f = fixture();
        f.service
            .sign_in("http://h", "ana", "pw", true)
            .await
            .unwrap();
        f.service.sign_out().unwrap();
        assert_eq!(f.service.session().unwrap(), None);
    }
}
