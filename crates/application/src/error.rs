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
    /// The server refused because of what it already holds (the account
    /// already has a household, the name is taken).
    #[error("{0}")]
    Conflict(String),
    #[error("no sync server is configured")]
    NoServer,
    #[error("the server address must start with https://")]
    InsecureUrl,
    /// A pinned server presented another certificate.
    #[error(
        "the server's certificate changed. If the server was reinstalled or its certificate reset, sign out and sign in again; otherwise someone may be intercepting the connection"
    )]
    CertificateChanged,
    /// No pinned fingerprint, and no public authority vouches for it.
    #[error("the server's certificate is not trusted; sign in again to check its fingerprint")]
    UntrustedCertificate,
    #[error("{0}")]
    TooManyAttempts(String),
    #[error("your session has ended, please sign in again")]
    SessionExpired,
    #[error("sign in first")]
    NotSignedIn,
}

pub type AppResult<T> = Result<T, AppError>;
