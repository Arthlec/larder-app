use std::sync::Arc;

use crate::error::{AppError, AppResult};
use crate::ports::{Household, Probe, ServerAddress, ServerGateway, SettingsRepository, SyncStore};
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

    /// Checks the address and looks at the server's certificate, before
    /// any password is sent. Returns the cleaned address and what the user
    /// must confirm, if anything.
    pub async fn probe(&self, server_url: &str) -> AppResult<(String, Probe)> {
        let url = normalise_url(server_url)?;
        let probe = self.gateway.probe(&url).await?;
        Ok((url, probe))
    }

    /// Signs in (or creates the account when `register` is set) and
    /// remembers the session. `fingerprint` is the certificate fingerprint
    /// the user confirmed after [`Self::probe`], or `None` for a server with
    /// a publicly trusted certificate.
    pub async fn sign_in(
        &self,
        server_url: &str,
        fingerprint: Option<&str>,
        username: &str,
        password: &str,
        register: bool,
    ) -> AppResult<Session> {
        let server = ServerAddress {
            url: normalise_url(server_url)?,
            fingerprint: fingerprint.map(|f| f.trim().to_lowercase()),
        };
        let username = username.trim().to_string();
        let token = if register {
            self.gateway.register(&server, &username, password).await?
        } else {
            self.gateway.login(&server, &username, password).await?
        };
        let mut session = Session {
            server_url: server.url,
            server_fingerprint: server.fingerprint,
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

    /// Ends the session on the server if it can be reached, and forgets it
    /// here in any case: signing out must work offline too.
    pub async fn sign_out(&self) -> AppResult<()> {
        if let Some(session) = self.session()? {
            let _ = self.gateway.logout(&session).await;
        }
        self.save_session(None)
    }

    /// Ends the account's sessions on every device, this one included. Needs
    /// the server: if it cannot be reached, nothing changes.
    pub async fn sign_out_everywhere(&self) -> AppResult<()> {
        let session = self.require_session()?;
        let result = self.gateway.logout_all(&session).await;
        self.ended(result)?;
        self.save_session(None)
    }

    pub async fn create_household(&self, name: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let result = self.gateway.create_household(&session, name.trim()).await;
        let household = self.ended(result)?;
        self.enter_household(&mut session, household)?;
        Ok(session)
    }

    pub async fn join_household(&self, invite_code: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let result = self
            .gateway
            .join_household(&session, invite_code.trim())
            .await;
        let household = self.ended(result)?;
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
            let result = self.gateway.push(&session, batch).await;
            self.ended(result)?;
            self.store.mark_pushed(batch)?;
        }
        let mut pulled = 0;
        let mut cursor = self.store.cursor()?;
        loop {
            let result = self.gateway.pull(&session, cursor).await;
            let page = self.ended(result)?;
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

    /// A server that no longer accepts the token has ended the session
    /// (sign-out elsewhere, expiry, revocation): forget it here too.
    fn ended<T>(&self, result: AppResult<T>) -> AppResult<T> {
        match result {
            Err(AppError::Unauthorized(_)) => {
                self.save_session(None)?;
                Err(AppError::SessionExpired)
            }
            other => other,
        }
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

/// Trims the address and refuses anything but HTTPS: passwords and the
/// session token must never travel in clear.
fn normalise_url(raw: &str) -> AppResult<String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err(AppError::NoServer);
    }
    if !url.to_ascii_lowercase().starts_with("https://") {
        return Err(AppError::InsecureUrl);
    }
    let rest = url[8..].trim_end_matches('/');
    if rest.is_empty() {
        return Err(AppError::NoServer);
    }
    Ok(format!("https://{rest}"))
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

    /// What the user confirmed; given in upper case to check normalisation.
    const PIN: Option<&str> = Some(" AB12 ");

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
            .sign_in("https://home:8080/", PIN, " ana ", "pw", true)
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
            .sign_in("https://home:8080/", PIN, " ana ", "pw", true)
            .await
            .unwrap();
        assert_eq!(session.server_url, "https://home:8080");
        assert_eq!(session.server_fingerprint.as_deref(), Some("ab12"));
        assert_eq!(session.username, "ana");
        assert_eq!(session.household, None);
        assert_eq!(f.service.session().unwrap(), Some(session));
    }

    #[tokio::test]
    async fn sign_in_requires_a_server_url() {
        let f = fixture();
        assert_eq!(
            f.service
                .sign_in("  ", None, "ana", "pw", false)
                .await
                .unwrap_err(),
            AppError::NoServer
        );
    }

    #[tokio::test]
    async fn wrong_password_does_not_create_a_session() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.service.sign_out().await.unwrap();
        let err = f
            .service
            .sign_in("https://h", PIN, "ana", "nope", false)
            .await;
        assert!(matches!(err, Err(AppError::Unauthorized(_))));
        assert_eq!(f.service.session().unwrap(), None);
    }

    #[tokio::test]
    async fn sign_in_to_account_with_household_restores_it_and_resets_sync() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.service.sign_out().await.unwrap();
        let session = f
            .service
            .sign_in("https://home:8080", PIN, "ana", "pw", false)
            .await
            .unwrap();
        assert_eq!(session.household.as_deref(), Some("Home"));
        assert!(f.store.was_reset());
    }

    #[tokio::test]
    async fn creating_household_records_invite_code_and_resets_sync() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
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
            .sign_in("https://h", PIN, "ana", "pw", true)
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
            .sign_in("https://h", PIN, "ana", "pw", true)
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
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.service.sign_out().await.unwrap();
        assert_eq!(f.service.session().unwrap(), None);
    }

    #[tokio::test]
    async fn plain_http_and_other_schemes_are_refused() {
        let f = fixture();
        for url in ["http://home:8080", "home:8080", "ftp://home"] {
            assert_eq!(
                f.service
                    .sign_in(url, None, "ana", "pw", true)
                    .await
                    .unwrap_err(),
                AppError::InsecureUrl,
                "{url}"
            );
            assert_eq!(
                f.service.probe(url).await.unwrap_err(),
                AppError::InsecureUrl
            );
        }
        assert_eq!(
            f.service.probe("https://").await.unwrap_err(),
            AppError::NoServer
        );
        // Nothing was sent anywhere.
        assert!(f.server.probed().is_empty());
    }

    #[tokio::test]
    async fn probe_cleans_the_address_and_reports_the_fingerprint() {
        let f = fixture();
        let (url, probe) = f.service.probe(" HTTPS://home:8080/ ").await.unwrap();
        assert_eq!(url, "https://home:8080");
        assert_eq!(
            probe,
            Probe::Unverified {
                fingerprint: "ab12".into()
            }
        );
        assert_eq!(f.server.probed(), ["https://home:8080"]);
    }

    #[tokio::test]
    async fn the_confirmed_fingerprint_is_used_for_every_request() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.store.add_pending(record(1));
        f.service.sync().await.unwrap();
        assert!(
            f.server
                .fingerprints_seen()
                .iter()
                .all(|seen| seen.as_deref() == Some("ab12"))
        );
    }

    #[tokio::test]
    async fn sign_out_ends_the_session_on_the_server_and_works_offline() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.service.sign_out().await.unwrap();
        assert_eq!(f.server.logouts(), ["token-ana"]);

        f.service
            .sign_in("https://h", PIN, "ana", "pw", false)
            .await
            .unwrap();
        f.server.go_offline();
        f.service.sign_out().await.unwrap();
        assert_eq!(f.service.session().unwrap(), None);
    }

    #[tokio::test]
    async fn sign_out_everywhere_needs_the_server() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.server.go_offline();
        assert!(f.service.sign_out_everywhere().await.is_err());
        assert!(f.service.session().unwrap().is_some());
        f.server.go_online();
        f.service.sign_out_everywhere().await.unwrap();
        assert_eq!(f.server.logouts_all(), ["token-ana"]);
        assert_eq!(f.service.session().unwrap(), None);
    }

    #[tokio::test]
    async fn a_session_ended_by_the_server_is_forgotten() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.server.revoke_tokens();
        assert_eq!(
            f.service.sync().await.unwrap_err(),
            AppError::SessionExpired
        );
        assert_eq!(f.service.session().unwrap(), None);
    }
}
