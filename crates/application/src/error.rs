use larder_domain::ValidationError;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    Validation(#[from] ValidationError),
    #[error("not found")]
    NotFound,
    #[error("storage error: {0}")]
    Storage(String),
    #[error("network error: {0}")]
    Network(String),
    /// The server or recipe provider refused the credentials.
    #[error("not authorised: {0}")]
    Unauthorized(String),
    /// The remote side answered, but with an error.
    #[error("{0}")]
    Remote(String),
    #[error("no sync server is configured")]
    NoServer,
    #[error("sign in first")]
    NotSignedIn,
}

pub type AppResult<T> = Result<T, AppError>;
