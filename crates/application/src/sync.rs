use std::sync::Arc;

use crate::error::{AppError, AppResult};
use crate::ports::{
    Household, Probe, ServerAddress, ServerGateway, SettingsRepository, SyncRecord, SyncStore,
};
use crate::settings::Session;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncReport {
    /// Local changes the server took.
    pub pushed: usize,
    /// Remote changes that modified local data, among them local changes
    /// that lost against another device's.
    pub pulled: usize,
    /// Remote changes this version of the app cannot read: written by a
    /// newer one.
    pub skipped: usize,
}

/// Records sent per push request.
const PUSH_BATCH: usize = 200;
/// Payload sent per push request, well under what the server accepts: a
/// recipe can be large, and 200 of them would be refused as one request.
const PUSH_BATCH_BYTES: usize = 4 * 1024 * 1024;

/// Cuts `records` into requests of at most [`PUSH_BATCH`] records and
/// [`PUSH_BATCH_BYTES`] of payload; a record larger than that goes alone.
fn batches(records: &[SyncRecord]) -> Vec<&[SyncRecord]> {
    let mut out = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    for (i, record) in records.iter().enumerate() {
        let full = i - start == PUSH_BATCH || bytes + record.payload.len() > PUSH_BATCH_BYTES;
        if full && i > start {
            out.push(&records[start..i]);
            (start, bytes) = (i, 0);
        }
        bytes += record.payload.len();
    }
    if start < records.len() {
        out.push(&records[start..]);
    }
    out
}

/// Whether one round of push and pull was enough.
enum Round {
    Done,
    /// The server is not the database this device synced with before:
    /// everything was marked to be sent and fetched again.
    StartOver,
}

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
        let household = match self.gateway.household(&session).await {
            Ok(household) => household,
            Err(e) => {
                // Not keeping the session: do not leave it open on the
                // server either.
                let _ = self.gateway.logout(&session).await;
                return Err(e);
            }
        };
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
        self.ended(&session, result)?;
        self.save_session(None)
    }

    pub async fn create_household(&self, name: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let result = self.gateway.create_household(&session, name.trim()).await;
        let household = self.or_current_household(&session, result).await?;
        self.enter_household(&mut session, household)?;
        Ok(session)
    }

    pub async fn join_household(&self, invite_code: &str) -> AppResult<Session> {
        let mut session = self.require_session()?;
        let result = self
            .gateway
            .join_household(&session, invite_code.trim())
            .await;
        let household = self.or_current_household(&session, result).await?;
        self.enter_household(&mut session, household)?;
        Ok(session)
    }

    /// Sends local changes, then fetches and applies remote ones.
    pub async fn sync(&self) -> AppResult<SyncReport> {
        let mut session = self.require_session()?;
        if session.household.is_none() {
            // The household may have been created or joined in a request
            // whose answer never arrived, or from another device.
            let result = self.gateway.household(&session).await;
            match self.ended(&session, result)? {
                Some(household) => self.enter_household(&mut session, household)?,
                None => {
                    return Err(AppError::Remote(
                        "create or join a household before syncing".into(),
                    ));
                }
            }
        }
        let mut report = SyncReport::default();
        // A second round only when the first found another database.
        for _ in 0..2 {
            if let Round::Done = self.round(&session, &mut report).await? {
                break;
            }
        }
        Ok(report)
    }

    async fn round(&self, session: &Session, report: &mut SyncReport) -> AppResult<Round> {
        // A push that fails must not keep this device from receiving: the
        // error is given once the pull is done.
        let push_failure = self.push_pending(session, report).await?.err();
        let mut cursor = self.store.cursor()?;
        loop {
            let result = self.gateway.pull(session, cursor).await;
            let page = match self.ended(session, result) {
                Ok(page) => page,
                Err(e @ AppError::SessionExpired) => return Err(e),
                // The same trouble, most likely: name the first.
                Err(e) => return Err(push_failure.unwrap_or(e)),
            };
            // A server that names its database lets a restored backup be
            // noticed: another name, or fewer changes than this device has
            // already taken. The cursor then points into a history that is
            // gone, and what the server lost is only on the devices.
            if !page.generation.is_empty() {
                let known = self.store.generation()?;
                let other = known.as_ref().is_some_and(|g| *g != page.generation);
                if other || page.latest < cursor {
                    self.store.reset()?;
                    self.store.set_generation(&page.generation)?;
                    return Ok(Round::StartOver);
                }
                if known.is_none() {
                    self.store.set_generation(&page.generation)?;
                }
            }
            // Guard against a server that does not advance the cursor.
            if page.records.is_empty() || page.cursor <= cursor {
                break;
            }
            let applied = self.store.apply_remote(&page.records, page.cursor)?;
            report.pulled += applied.changed;
            report.skipped += applied.skipped;
            cursor = page.cursor;
        }
        match push_failure {
            Some(e) => Err(e),
            None => Ok(Round::Done),
        }
    }

    /// Sends what is pending. The outer error ends the sync (session over,
    /// local storage); the inner one is a push the server did not take.
    async fn push_pending(
        &self,
        session: &Session,
        report: &mut SyncReport,
    ) -> AppResult<AppResult<()>> {
        let pending = self.store.pending()?;
        // In batches, so a first sync of a large pantry stays under the
        // server's request limits; each answered batch is recorded at once,
        // so a failure midway does not resend what already went through.
        for batch in batches(&pending) {
            let result = self.gateway.push(session, batch).await;
            let pushed = match self.ended(session, result) {
                Ok(pushed) => pushed,
                Err(e @ AppError::SessionExpired) => return Err(e),
                Err(e) => return Ok(Err(e)),
            };
            let taken_back = self.store.mark_pushed(batch, &pushed.superseded)?;
            report.pushed += pushed.accepted;
            report.pulled += taken_back.changed;
            report.skipped += taken_back.skipped;
        }
        Ok(Ok(()))
    }

    /// A server that no longer accepts the token has ended the session
    /// (sign-out elsewhere, expiry, revocation): forget it here too, unless
    /// the user has signed in again while the request was on its way.
    fn ended<T>(&self, used: &Session, result: AppResult<T>) -> AppResult<T> {
        match result {
            Err(AppError::Unauthorized(_)) => {
                if self
                    .session()?
                    .is_some_and(|current| current.token == used.token)
                {
                    self.save_session(None)?;
                }
                Err(AppError::SessionExpired)
            }
            other => other,
        }
    }

    /// The household just created or joined. When the server answers that
    /// the account already has one (an earlier request went through and
    /// its answer was lost, or it was done on another device), that one.
    async fn or_current_household(
        &self,
        session: &Session,
        result: AppResult<Household>,
    ) -> AppResult<Household> {
        match self.ended(session, result) {
            Err(AppError::Conflict(reason)) => {
                let current = self.gateway.household(session).await;
                self.ended(session, current)?
                    .ok_or(AppError::Conflict(reason))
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
    use crate::testing::{FakeServer, MemSettings, MemSyncStore, UNREADABLE};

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

    #[test]
    fn a_push_request_is_bounded_in_bytes_as_well_as_in_records() {
        let sized = |bytes: usize| SyncRecord {
            payload: "x".repeat(bytes),
            ..record(1)
        };
        let half = PUSH_BATCH_BYTES / 2;
        let records = [
            sized(half),
            sized(half),
            sized(1),
            sized(PUSH_BATCH_BYTES + 1),
            sized(1),
        ];
        let sizes: Vec<usize> = batches(&records).iter().map(|b| b.len()).collect();
        // Two halves fill a request; one too large for any goes alone.
        assert_eq!(sizes, [2, 1, 1, 1]);
        assert!(batches(&[]).is_empty());
    }

    #[tokio::test]
    async fn an_edit_that_lost_is_replaced_by_the_version_that_won() {
        let f = fixture();
        signed_in_with_household(&f).await;
        // Another device changed the item, and this device has seen it.
        let theirs = record(100);
        f.server.seed(theirs.clone());
        f.service.sync().await.unwrap();
        // The other device changes it again; this one edits its old copy
        // with a clock that is behind.
        let winner = SyncRecord {
            updated_at: 200,
            payload: r#"{"by":"them"}"#.into(),
            ..theirs.clone()
        };
        f.server.seed(winner.clone());
        f.store.add_pending(SyncRecord {
            updated_at: 150,
            payload: r#"{"by":"me"}"#.into(),
            ..theirs
        });

        let report = f.service.sync().await.unwrap();

        // Both sides end with the same version, and nothing is left to send.
        assert_eq!(f.store.rows(), std::slice::from_ref(&winner));
        assert_eq!(f.server.stored(), [winner]);
        assert!(f.store.pending().unwrap().is_empty());
        assert_eq!((report.pushed, report.pulled), (0, 1));
    }

    #[tokio::test]
    async fn a_record_this_app_cannot_read_is_left_aside_and_sync_goes_on() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.server.seed(SyncRecord {
            payload: UNREADABLE.into(),
            ..record(1)
        });
        f.server.seed(record(2));
        let report = f.service.sync().await.unwrap();
        assert_eq!((report.pulled, report.skipped), (1, 1));
        assert_eq!(f.store.cursor().unwrap(), 2);
        // It is not asked for again at every sync.
        assert_eq!(f.service.sync().await.unwrap(), SyncReport::default());
    }

    #[tokio::test]
    async fn a_refused_push_does_not_keep_the_device_from_receiving() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.store.add_pending(record(10));
        f.server.seed(record(20));
        f.server.refuse_pushes();
        assert!(matches!(f.service.sync().await, Err(AppError::Remote(_))));
        assert_eq!(f.store.applied().len(), 1);
        assert_eq!(f.store.pending().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_restored_server_gets_everything_again() {
        let f = fixture();
        signed_in_with_household(&f).await;
        f.store.add_pending(record(10));
        f.server.seed(record(20));
        f.service.sync().await.unwrap();
        assert_eq!(f.server.stored().len(), 2);

        f.server.restore_empty_backup();
        let report = f.service.sync().await.unwrap();

        // What the server lost comes back from this device, both the
        // device's own change and the one it had received.
        assert!(f.store.was_reset());
        assert_eq!(f.server.stored().len(), 2);
        assert_eq!(report.pushed, 2);
        assert!(f.store.pending().unwrap().is_empty());
        assert_eq!(f.store.cursor().unwrap(), 2);
        // Once: the next sync finds the same database.
        f.store.clear_reset_flag();
        f.service.sync().await.unwrap();
        assert!(!f.store.was_reset());
    }

    #[tokio::test]
    async fn a_household_joined_without_this_device_knowing_is_found() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.server.join_behind_the_back_of("ana");
        f.store.add_pending(record(1));

        // Creating again is answered "already in one": that one is taken.
        let session = f.service.create_household("Home").await.unwrap();
        assert_eq!(session.household.as_deref(), Some("Home"));
        assert_eq!(session.invite_code.as_deref(), Some("INVITE1"));
        assert!(f.store.was_reset());
    }

    #[tokio::test]
    async fn sync_looks_for_the_household_before_giving_up() {
        let f = fixture();
        f.service
            .sign_in("https://h", PIN, "ana", "pw", true)
            .await
            .unwrap();
        f.server.join_behind_the_back_of("ana");
        f.store.add_pending(record(1));
        assert_eq!(f.service.sync().await.unwrap().pushed, 1);
        let session = f.service.session().unwrap().unwrap();
        assert_eq!(session.household.as_deref(), Some("Home"));
    }

    #[tokio::test]
    async fn a_sign_in_that_cannot_be_completed_leaves_no_session_anywhere() {
        let f = fixture();
        f.server.break_me();
        let result = f.service.sign_in("https://h", PIN, "ana", "pw", true).await;
        assert!(matches!(result, Err(AppError::Remote(_))));
        assert_eq!(f.service.session().unwrap(), None);
        assert_eq!(f.server.logouts(), ["token-ana"]);
    }

    #[tokio::test]
    async fn an_answer_about_an_old_session_does_not_end_the_new_one() {
        let f = fixture();
        signed_in_with_household(&f).await;
        let old = f.service.session().unwrap().unwrap();
        let newer = Session {
            token: "token-after-signing-in-again".into(),
            ..old.clone()
        };
        f.service.save_session(Some(newer.clone())).unwrap();
        let late: AppResult<()> = Err(AppError::Unauthorized("sign in again".into()));
        assert_eq!(
            f.service.ended(&old, late).unwrap_err(),
            AppError::SessionExpired
        );
        assert_eq!(f.service.session().unwrap(), Some(newer));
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
