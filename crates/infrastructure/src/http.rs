use std::time::Duration;

use async_trait::async_trait;
use larder_application::error::{AppError, AppResult};

use crate::sqlite::Database;

/// Minimal HTTP GET, so recipe adapters can be tested without a network.
#[async_trait]
pub trait HttpGet: Send + Sync {
    /// Body of a successful response.
    async fn get(&self, url: &str) -> AppResult<String>;
}

pub(crate) fn network(e: reqwest::Error) -> AppError {
    // Without the URL: it may carry an API key.
    AppError::Network(e.without_url().to_string())
}

/// Client for the recipe providers: HTTPS only (an API key can travel in
/// the query string), checked against the bundled public roots.
///
/// Fails if the client cannot be built: falling back to a default client
/// would drop the HTTPS-only rule and the timeout without a word.
pub(crate) fn client() -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("larder/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(network)
}

pub struct ReqwestHttp {
    client: reqwest::Client,
}

impl ReqwestHttp {
    pub fn new() -> AppResult<Self> {
        Ok(Self { client: client()? })
    }
}

#[async_trait]
impl HttpGet for ReqwestHttp {
    async fn get(&self, url: &str) -> AppResult<String> {
        let response = self.client.get(url).send().await.map_err(network)?;
        let status = response.status();
        if status.is_success() {
            return response.text().await.map_err(network);
        }
        Err(match status.as_u16() {
            401 | 403 => AppError::Unauthorized("the recipe provider rejected the API key".into()),
            402 | 429 => AppError::Remote("recipe provider quota reached, try again later".into()),
            code => AppError::Remote(format!("recipe provider answered with status {code}")),
        })
    }
}

/// Serves repeat requests from the SQLite cache for `max_age`.
pub struct CachedHttp<H> {
    inner: H,
    db: Database,
    max_age_ms: i64,
}

impl<H> CachedHttp<H> {
    pub fn new(inner: H, db: Database, max_age: Duration) -> Self {
        Self {
            inner,
            db,
            max_age_ms: max_age.as_millis() as i64,
        }
    }
}

#[async_trait]
impl<H: HttpGet> HttpGet for CachedHttp<H> {
    async fn get(&self, url: &str) -> AppResult<String> {
        let key = cache_key(url);
        if let Some(body) = self.db.cache_get(&key, self.max_age_ms)? {
            return Ok(body);
        }
        let body = self.inner.get(url).await?;
        self.db.cache_put(&key, &body, self.max_age_ms)?;
        Ok(body)
    }
}

/// The URL without its `apiKey` parameter, so the key is not written to the
/// database a second time and a changed key still hits the cache.
fn cache_key(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !p.starts_with("apiKey="))
        .collect();
    format!("{base}?{}", kept.join("&"))
}

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// Answers from a fixed table of URL -> body and records what was asked.
    #[derive(Default)]
    pub struct FakeHttp {
        responses: Mutex<HashMap<String, AppResult<String>>>,
        requested: Mutex<Vec<String>>,
    }

    impl FakeHttp {
        pub fn with(self, url: &str, body: &str) -> Self {
            self.responses
                .lock()
                .unwrap()
                .insert(url.into(), Ok(body.into()));
            self
        }

        pub fn failing(self, url: &str, error: AppError) -> Self {
            self.responses
                .lock()
                .unwrap()
                .insert(url.into(), Err(error));
            self
        }

        pub fn requested(&self) -> Vec<String> {
            self.requested.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl HttpGet for FakeHttp {
        async fn get(&self, url: &str) -> AppResult<String> {
            self.requested.lock().unwrap().push(url.to_string());
            self.responses
                .lock()
                .unwrap()
                .get(url)
                .cloned()
                .unwrap_or_else(|| Err(AppError::Network(format!("no fake response for {url}"))))
        }
    }

    #[async_trait]
    impl HttpGet for std::sync::Arc<FakeHttp> {
        async fn get(&self, url: &str) -> AppResult<String> {
            self.as_ref().get(url).await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::testing::FakeHttp;
    use super::*;

    #[tokio::test]
    async fn second_request_is_served_from_cache() {
        let fake = Arc::new(FakeHttp::default().with("http://x/a", "A"));
        let db = Database::in_memory().unwrap();
        let cached = CachedHttp::new(fake.clone(), db, Duration::from_secs(60));
        assert_eq!(cached.get("http://x/a").await.unwrap(), "A");
        assert_eq!(cached.get("http://x/a").await.unwrap(), "A");
        assert_eq!(fake.requested().len(), 1);
    }

    #[test]
    fn cache_key_drops_the_api_key() {
        assert_eq!(cache_key("http://x/a?i=1&apiKey=s3cret"), "http://x/a?i=1");
        assert_eq!(cache_key("http://x/a?apiKey=s3cret&i=1"), "http://x/a?i=1");
        assert_eq!(cache_key("http://x/a"), "http://x/a");
    }

    #[tokio::test]
    async fn errors_are_not_cached() {
        let fake = Arc::new(FakeHttp::default());
        let db = Database::in_memory().unwrap();
        let cached = CachedHttp::new(fake.clone(), db, Duration::from_secs(60));
        assert!(cached.get("http://x/a").await.is_err());
        assert!(cached.get("http://x/a").await.is_err());
        assert_eq!(fake.requested().len(), 2);
    }
}
