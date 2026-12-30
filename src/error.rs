use std::{fmt, time::Duration};

/// Non-success statuses retain their response body for deliberate inspection.
/// Display and Debug never print request URLs, headers, JSON, or server error bodies.
#[derive(thiserror::Error)]
pub enum KarboError {
    #[error("Karbo rejected the bot credentials (401)")]
    AuthenticationError(String),
    #[error("Karbo denied this operation (403)")]
    ForbiddenError(String),
    #[error("Karbo resource not found (404)")]
    NotFoundError(String),
    #[error("invalid request or upload")]
    ValidationError(String),
    /// `code` is the server's reason when it gives one, e.g. `rate_limit_exceeded`
    /// or `ask_chat_cooldown` (this user declined within the last 24 hours).
    #[error("Karbo rate limit exceeded (429)")]
    RateLimitError {
        retry_after: Option<Duration>,
        code: Option<String>,
    },
    #[error("Karbo HTTP status {status}")]
    APIError { status: u16, body: String },
    #[error("invalid client configuration: {0}")]
    Config(&'static str),
    #[error("Karbo HTTP transport error")]
    Transport(#[source] reqwest::Error),
    #[error("unexpected response payload")]
    Decode(#[from] serde_json::Error),
    #[error("image file I/O failed")]
    Io(#[from] std::io::Error),
    #[error("request timed out")]
    Timeout,
    #[error("response exceeded configured limit")]
    ResponseTooLarge,
    #[error("client has been closed")]
    Closed,
    #[error("pagination did not finish within the requested bound")]
    PageLimit,
}
impl fmt::Debug for KarboError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl From<reqwest::Error> for KarboError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else {
            Self::Transport(e.without_url())
        }
    }
}
pub type Result<T> = std::result::Result<T, KarboError>;
