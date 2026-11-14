//! Adapters implementing the application ports.

pub mod clock;
pub mod db_key;
pub mod http;
pub mod notifier;
pub mod recipes;
pub mod scheduler;
pub mod server;
pub mod sqlite;
pub mod tls;

pub use clock::SystemClock;
pub use http::{HttpGet, ReqwestHttp};
pub use notifier::SystemNotifier;
pub use recipes::ProviderSelector;
pub use scheduler::{NoopScheduler, plan_json};
pub use server::HttpServerGateway;
pub use sqlite::{Database, DatabaseKey, Opened, SqliteRepo, SqliteSettings, SqliteSyncStore};
