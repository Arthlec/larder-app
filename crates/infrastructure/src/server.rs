//! Client for the Larder household server.

use async_trait::async_trait;
use larder_api_types as api;
use larder_application::error::{AppError, AppResult};
use larder_application::ports::{
    EntityKind, Household, Probe, PullResult, PushResult, ServerAddress, ServerGateway, SyncRecord,
};
use larder_application::settings::Session;
use serde::Serialize;
use serde::de::DeserializeOwned;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::http::network;
use crate::tls;

/// Talks to the household server over HTTPS only, checking its certificate
/// against the session's pinned fingerprint (see [`crate::tls`]).
pub struct HttpServerGateway {
    /// One client per pinned fingerprint (`None`: public authorities).
    clients: Mutex<HashMap<Option<String>, reqwest::Client>>,
    /// Tests talk to a plain-HTTP mock server.
    #[cfg(test)]
    plain_http: bool,
}

impl HttpServerGateway {
    pub fn new() -> Self {
        Self {
            clients: Mutex::default(),
            #[cfg(test)]
            plain_http: false,
        }
    }

    #[cfg(test)]
    fn plain_http_for_tests() -> Self {
        Self {
            clients: Mutex::default(),
            plain_http: true,
        }
    }

    fn client(&self, pin: Option<&str>) -> AppResult<reqwest::Client> {
        let key = pin.map(str::to_string);
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(client) = clients.get(&key) {
            return Ok(client.clone());
        }
        let builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("larder/", env!("CARGO_PKG_VERSION")));
        #[cfg(test)]
        let builder = if self.plain_http {
            builder
        } else {
            builder
                .https_only(true)
                .use_preconfigured_tls(tls::client_config(pin))
        };
        #[cfg(not(test))]
        let builder = builder
            .https_only(true)
            .use_preconfigured_tls(tls::client_config(pin));
        let client = builder
            .build()
            .map_err(|e| AppError::Network(e.to_string()))?;
        clients.insert(key, client.clone());
        Ok(client)
    }

    fn for_session(&self, session: &Session) -> AppResult<reqwest::Client> {
        self.client(session.server_fingerprint.as_deref())
    }

    async fn send<T: DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> AppResult<T> {
        let response = self.respond(request).await?;
        response.json().await.map_err(failure)
    }

    /// The response if successful; the server's explanation otherwise.
    async fn respond(&self, request: reqwest::RequestBuilder) -> AppResult<reqwest::Response> {
        let response = request.send().await.map_err(failure)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let message = response
            .json::<api::ErrorResponse>()
            .await
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("server answered with status {}", status.as_u16()));
        Err(match status.as_u16() {
            // Only 401 says the session is over. 403 is a refusal that
            // signing in again would not change (registration closed).
            401 => AppError::Unauthorized(message),
            409 => AppError::Conflict(message),
            429 => AppError::TooManyAttempts(message),
            _ => AppError::Remote(message),
        })
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        client: reqwest::Client,
        url: String,
        token: Option<&str>,
        body: &B,
    ) -> AppResult<T> {
        let mut request = client.post(url).json(body);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        self.send(request).await
    }

    async fn post_empty(&self, session: &Session, route: &str) -> AppResult<()> {
        let request = self
            .for_session(session)?
            .post(format!("{}{route}", session.server_url))
            .bearer_auth(&session.token);
        self.respond(request).await.map(|_| ())
    }
}

/// A failed request: certificate problems are told apart from an
/// unreachable server.
fn failure(e: reqwest::Error) -> AppError {
    tls::classify(&e).unwrap_or_else(|| network(e))
}

impl Default for HttpServerGateway {
    fn default() -> Self {
        Self::new()
    }
}

fn to_dto(kind: EntityKind) -> api::EntityKind {
    match kind {
        EntityKind::PantryItem => api::EntityKind::PantryItem,
        EntityKind::ShoppingItem => api::EntityKind::ShoppingItem,
        EntityKind::Recipe => api::EntityKind::Recipe,
    }
}

fn from_dto(kind: api::EntityKind) -> EntityKind {
    match kind {
        api::EntityKind::PantryItem => EntityKind::PantryItem,
        api::EntityKind::ShoppingItem => EntityKind::ShoppingItem,
        api::EntityKind::Recipe => EntityKind::Recipe,
    }
}

fn from_record(dto: api::SyncRecordDto) -> SyncRecord {
    SyncRecord {
        kind: from_dto(dto.kind),
        id: dto.id,
        updated_at: dto.updated_at,
        deleted: dto.deleted,
        payload: dto.payload,
    }
}

fn household(dto: api::HouseholdDto) -> Household {
    Household {
        name: dto.name,
        invite_code: dto.invite_code,
    }
}

#[async_trait]
impl ServerGateway for HttpServerGateway {
    async fn probe(&self, url: &str) -> AppResult<Probe> {
        tls::probe(url).await
    }

    async fn register(
        &self,
        server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String> {
        let body = api::Credentials {
            username: username.into(),
            password: password.into(),
        };
        let client = self.client(server.fingerprint.as_deref())?;
        let response: api::TokenResponse = self
            .post(client, format!("{}/auth/register", server.url), None, &body)
            .await?;
        Ok(response.token)
    }

    async fn login(
        &self,
        server: &ServerAddress,
        username: &str,
        password: &str,
    ) -> AppResult<String> {
        let body = api::Credentials {
            username: username.into(),
            password: password.into(),
        };
        let client = self.client(server.fingerprint.as_deref())?;
        let response: api::TokenResponse = self
            .post(client, format!("{}/auth/login", server.url), None, &body)
            .await?;
        Ok(response.token)
    }

    async fn logout(&self, session: &Session) -> AppResult<()> {
        self.post_empty(session, "/auth/logout").await
    }

    async fn logout_all(&self, session: &Session) -> AppResult<()> {
        self.post_empty(session, "/auth/logout-all").await
    }

    async fn household(&self, session: &Session) -> AppResult<Option<Household>> {
        let request = self
            .for_session(session)?
            .get(format!("{}/me", session.server_url))
            .bearer_auth(&session.token);
        let me: api::MeResponse = self.send(request).await?;
        Ok(me.household.map(household))
    }

    async fn create_household(&self, session: &Session, name: &str) -> AppResult<Household> {
        let body = api::CreateHousehold { name: name.into() };
        self.post(
            self.for_session(session)?,
            format!("{}/households", session.server_url),
            Some(&session.token),
            &body,
        )
        .await
        .map(household)
    }

    async fn join_household(&self, session: &Session, invite_code: &str) -> AppResult<Household> {
        let body = api::JoinHousehold {
            invite_code: invite_code.into(),
        };
        self.post(
            self.for_session(session)?,
            format!("{}/households/join", session.server_url),
            Some(&session.token),
            &body,
        )
        .await
        .map(household)
    }

    async fn push(&self, session: &Session, records: &[SyncRecord]) -> AppResult<PushResult> {
        let body = api::PushRequest {
            records: records
                .iter()
                .map(|r| api::SyncRecordDto {
                    kind: to_dto(r.kind),
                    id: r.id,
                    updated_at: r.updated_at,
                    deleted: r.deleted,
                    payload: r.payload.clone(),
                })
                .collect(),
        };
        let response: api::PushResponse = self
            .post(
                self.for_session(session)?,
                format!("{}/sync/push", session.server_url),
                Some(&session.token),
                &body,
            )
            .await?;
        Ok(PushResult {
            accepted: response.accepted,
            superseded: response.superseded.into_iter().map(from_record).collect(),
        })
    }

    async fn pull(&self, session: &Session, cursor: i64) -> AppResult<PullResult> {
        let request = self
            .for_session(session)?
            .get(format!("{}/sync/pull", session.server_url))
            .query(&[("cursor", cursor)])
            .bearer_auth(&session.token);
        let response: api::PullResponse = self.send(request).await?;
        Ok(PullResult {
            records: response.records.into_iter().map(from_record).collect(),
            cursor: response.cursor,
            generation: response.generation,
            latest: response.latest,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn session(server: &MockServer) -> Session {
        Session {
            server_url: server.uri(),
            server_fingerprint: None,
            username: "ana".into(),
            token: "tok".into(),
            household: None,
            invite_code: None,
        }
    }

    fn address(server: &MockServer) -> ServerAddress {
        ServerAddress {
            url: server.uri(),
            fingerprint: None,
        }
    }

    #[tokio::test]
    async fn too_many_attempts_is_its_own_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(ResponseTemplate::new(429).set_body_json(
                serde_json::json!({"error": "too many attempts, try again in 1 minute(s)"}),
            ))
            .mount(&server)
            .await;
        let err = HttpServerGateway::plain_http_for_tests()
            .login(&address(&server), "ana", "bad")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            AppError::TooManyAttempts("too many attempts, try again in 1 minute(s)".into())
        );
    }

    #[tokio::test]
    async fn logout_routes_send_the_token() {
        let server = MockServer::start().await;
        for route in ["/auth/logout", "/auth/logout-all"] {
            Mock::given(method("POST"))
                .and(path(route))
                .and(header("authorization", "Bearer tok"))
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&server)
                .await;
        }
        let gateway = HttpServerGateway::plain_http_for_tests();
        gateway.logout(&session(&server)).await.unwrap();
        gateway.logout_all(&session(&server)).await.unwrap();
    }

    #[tokio::test]
    async fn the_real_client_refuses_plain_http() {
        let server = MockServer::start().await;
        let err = HttpServerGateway::new()
            .login(&address(&server), "ana", "pw")
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Network(_)), "{err:?}");
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn register_and_login_return_the_token() {
        let server = MockServer::start().await;
        let creds = serde_json::json!({"username": "ana", "password": "pw"});
        for route in ["/auth/register", "/auth/login"] {
            Mock::given(method("POST"))
                .and(path(route))
                .and(body_json(&creds))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"token": route})),
                )
                .mount(&server)
                .await;
        }
        let gateway = HttpServerGateway::plain_http_for_tests();
        assert_eq!(
            gateway
                .register(&address(&server), "ana", "pw")
                .await
                .unwrap(),
            "/auth/register"
        );
        assert_eq!(
            gateway.login(&address(&server), "ana", "pw").await.unwrap(),
            "/auth/login"
        );
    }

    #[tokio::test]
    async fn unauthorised_answer_carries_the_server_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/auth/login"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(serde_json::json!({"error": "wrong username or password"})),
            )
            .mount(&server)
            .await;
        let err = HttpServerGateway::plain_http_for_tests()
            .login(&address(&server), "ana", "bad")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            AppError::Unauthorized("wrong username or password".into())
        );
    }

    #[tokio::test]
    async fn other_errors_are_remote_errors_even_without_a_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/households/join"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let err = HttpServerGateway::plain_http_for_tests()
            .join_household(&session(&server), "X")
            .await
            .unwrap_err();
        assert_eq!(
            err,
            AppError::Remote("server answered with status 500".into())
        );
    }

    #[tokio::test]
    async fn unreachable_server_is_a_network_error() {
        let err = HttpServerGateway::plain_http_for_tests()
            .login(
                &ServerAddress {
                    url: "http://127.0.0.1:1".into(),
                    fingerprint: None,
                },
                "ana",
                "pw",
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Network(_)));
    }

    #[tokio::test]
    async fn household_is_read_from_me_with_bearer_token() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "username": "ana",
                "household": {"name": "Home", "invite_code": "ABC"}
            })))
            .mount(&server)
            .await;
        let found = HttpServerGateway::plain_http_for_tests()
            .household(&session(&server))
            .await
            .unwrap();
        assert_eq!(
            found,
            Some(Household {
                name: "Home".into(),
                invite_code: "ABC".into()
            })
        );
    }

    #[tokio::test]
    async fn push_sends_records_in_contract_format() {
        let server = MockServer::start().await;
        let id = larder_domain::new_id();
        Mock::given(method("POST"))
            .and(path("/sync/push"))
            .and(header("authorization", "Bearer tok"))
            .and(body_json(serde_json::json!({"records": [{
                "kind": "shopping_item", "id": id, "updated_at": 7,
                "deleted": true, "payload": ""
            }]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "accepted": 0,
                "superseded": [{"kind": "shopping_item", "id": id, "updated_at": 9,
                                "deleted": false, "payload": "{}"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let record = SyncRecord {
            kind: EntityKind::ShoppingItem,
            id,
            updated_at: 7,
            deleted: true,
            payload: String::new(),
        };
        let pushed = HttpServerGateway::plain_http_for_tests()
            .push(&session(&server), &[record])
            .await
            .unwrap();
        assert_eq!(pushed.accepted, 0);
        assert_eq!(
            pushed.superseded,
            [SyncRecord {
                kind: EntityKind::ShoppingItem,
                id,
                updated_at: 9,
                deleted: false,
                payload: "{}".into()
            }]
        );
    }

    #[tokio::test]
    async fn an_older_server_answers_without_the_newer_fields() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/sync/push"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"accepted": 0})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/sync/pull"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"records": [], "cursor": 3})),
            )
            .mount(&server)
            .await;
        let gateway = HttpServerGateway::plain_http_for_tests();
        let pushed = gateway.push(&session(&server), &[]).await.unwrap();
        assert!(pushed.superseded.is_empty());
        let page = gateway.pull(&session(&server), 3).await.unwrap();
        assert_eq!((page.generation.as_str(), page.latest), ("", 0));
    }

    #[tokio::test]
    async fn only_401_means_the_session_is_over() {
        let server = MockServer::start().await;
        for (route, status) in [("/households", 409), ("/households/join", 403)] {
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(
                    ResponseTemplate::new(status).set_body_json(serde_json::json!({"error": "no"})),
                )
                .mount(&server)
                .await;
        }
        let gateway = HttpServerGateway::plain_http_for_tests();
        assert_eq!(
            gateway
                .create_household(&session(&server), "Home")
                .await
                .unwrap_err(),
            AppError::Conflict("no".into())
        );
        assert_eq!(
            gateway
                .join_household(&session(&server), "X")
                .await
                .unwrap_err(),
            AppError::Remote("no".into())
        );
    }

    #[tokio::test]
    async fn pull_passes_cursor_and_maps_records() {
        let server = MockServer::start().await;
        let id = larder_domain::new_id();
        Mock::given(method("GET"))
            .and(path("/sync/pull"))
            .and(query_param("cursor", "5"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "records": [{"kind": "recipe", "id": id, "updated_at": 9,
                             "deleted": false, "payload": "{}"}],
                "cursor": 6, "generation": "abc", "latest": 8
            })))
            .mount(&server)
            .await;
        let page = HttpServerGateway::plain_http_for_tests()
            .pull(&session(&server), 5)
            .await
            .unwrap();
        assert_eq!(page.cursor, 6);
        assert_eq!((page.generation.as_str(), page.latest), ("abc", 8));
        assert_eq!(
            page.records,
            [SyncRecord {
                kind: EntityKind::Recipe,
                id,
                updated_at: 9,
                deleted: false,
                payload: "{}".into()
            }]
        );
    }
}
