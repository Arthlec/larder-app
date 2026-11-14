//! Client for the Larder household server.

use async_trait::async_trait;
use larder_api_types as api;
use larder_application::error::{AppError, AppResult};
use larder_application::ports::{EntityKind, Household, PullResult, ServerGateway, SyncRecord};
use larder_application::settings::Session;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::http::{client, network};

pub struct HttpServerGateway {
    client: reqwest::Client,
}

impl HttpServerGateway {
    pub fn new() -> Self {
        Self { client: client() }
    }

    async fn send<T: DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> AppResult<T> {
        let response = request.send().await.map_err(network)?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(network);
        }
        // The server explains errors in an ErrorResponse body.
        let message = response
            .json::<api::ErrorResponse>()
            .await
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("server answered with status {}", status.as_u16()));
        Err(match status.as_u16() {
            401 | 403 => AppError::Unauthorized(message),
            _ => AppError::Remote(message),
        })
    }

    async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        url: String,
        token: Option<&str>,
        body: &B,
    ) -> AppResult<T> {
        let mut request = self.client.post(url).json(body);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        self.send(request).await
    }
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

fn household(dto: api::HouseholdDto) -> Household {
    Household {
        name: dto.name,
        invite_code: dto.invite_code,
    }
}

#[async_trait]
impl ServerGateway for HttpServerGateway {
    async fn register(&self, url: &str, username: &str, password: &str) -> AppResult<String> {
        let body = api::Credentials {
            username: username.into(),
            password: password.into(),
        };
        let response: api::TokenResponse = self
            .post(format!("{url}/auth/register"), None, &body)
            .await?;
        Ok(response.token)
    }

    async fn login(&self, url: &str, username: &str, password: &str) -> AppResult<String> {
        let body = api::Credentials {
            username: username.into(),
            password: password.into(),
        };
        let response: api::TokenResponse =
            self.post(format!("{url}/auth/login"), None, &body).await?;
        Ok(response.token)
    }

    async fn household(&self, session: &Session) -> AppResult<Option<Household>> {
        let request = self
            .client
            .get(format!("{}/me", session.server_url))
            .bearer_auth(&session.token);
        let me: api::MeResponse = self.send(request).await?;
        Ok(me.household.map(household))
    }

    async fn create_household(&self, session: &Session, name: &str) -> AppResult<Household> {
        let body = api::CreateHousehold { name: name.into() };
        self.post(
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
            format!("{}/households/join", session.server_url),
            Some(&session.token),
            &body,
        )
        .await
        .map(household)
    }

    async fn push(&self, session: &Session, records: &[SyncRecord]) -> AppResult<()> {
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
        let _: api::PushResponse = self
            .post(
                format!("{}/sync/push", session.server_url),
                Some(&session.token),
                &body,
            )
            .await?;
        Ok(())
    }

    async fn pull(&self, session: &Session, cursor: i64) -> AppResult<PullResult> {
        let request = self
            .client
            .get(format!("{}/sync/pull", session.server_url))
            .query(&[("cursor", cursor)])
            .bearer_auth(&session.token);
        let response: api::PullResponse = self.send(request).await?;
        Ok(PullResult {
            records: response
                .records
                .into_iter()
                .map(|r| SyncRecord {
                    kind: from_dto(r.kind),
                    id: r.id,
                    updated_at: r.updated_at,
                    deleted: r.deleted,
                    payload: r.payload,
                })
                .collect(),
            cursor: response.cursor,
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
            username: "ana".into(),
            token: "tok".into(),
            household: None,
            invite_code: None,
        }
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
        let gateway = HttpServerGateway::new();
        assert_eq!(
            gateway.register(&server.uri(), "ana", "pw").await.unwrap(),
            "/auth/register"
        );
        assert_eq!(
            gateway.login(&server.uri(), "ana", "pw").await.unwrap(),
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
        let err = HttpServerGateway::new()
            .login(&server.uri(), "ana", "bad")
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
        let err = HttpServerGateway::new()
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
        let err = HttpServerGateway::new()
            .login("http://127.0.0.1:1", "ana", "pw")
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
        let found = HttpServerGateway::new()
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
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"accepted": 1})),
            )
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
        HttpServerGateway::new()
            .push(&session(&server), &[record])
            .await
            .unwrap();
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
                "cursor": 6
            })))
            .mount(&server)
            .await;
        let page = HttpServerGateway::new()
            .pull(&session(&server), 5)
            .await
            .unwrap();
        assert_eq!(page.cursor, 6);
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
