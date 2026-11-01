//! Error type shared by providers, storage and the service layer.

use std::time::Duration;

/// Everything that can go wrong while fetching, storing or applying a skin.
#[derive(Debug, thiserror::Error)]
pub enum SkinError {
    /// The argument (username, URL, id) was rejected before any request was made.
    #[error("{0}")]
    InvalidArgument(String),
    /// The remote service has no such profile / skin.
    #[error("{0}")]
    NotFound(String),
    /// HTTP 429 or a local rate limit; `retry_after` is the server hint when known.
    #[error("too many requests{}", fmt_retry(.retry_after))]
    RateLimited { retry_after: Option<Duration> },
    /// Transport failure, 5xx, unparsable response.
    #[error("{0}")]
    Http(String),
    /// A request or the whole operation exceeded its deadline.
    #[error("request timed out")]
    Timeout,
    /// The provider is not registered (or its name is unknown).
    #[error("skin provider is not registered: {0}")]
    UnknownProvider(String),
    /// The remote service answered with a structured failure.
    #[error("{0}")]
    Provider(String),
    /// Skin storage failed (I/O).
    #[error("skin storage: {0}")]
    Storage(String),
    /// Built-in skin restoring is switched off.
    #[error("skin restoring is disabled")]
    Disabled,
}

fn fmt_retry(d: &Option<Duration>) -> String {
    match d {
        Some(d) => format!(" (retry in {}s)", d.as_secs().max(1)),
        None => String::new(),
    }
}

impl SkinError {
    pub(crate) fn from_reqwest(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            SkinError::Timeout
        } else {
            // Strip the URL: it may carry a username but never secrets, but keep logs short.
            SkinError::Http(format!("request failed: {}", e.without_url()))
        }
    }
}

/// Convenience alias.
pub type Result<T, E = SkinError> = std::result::Result<T, E>;
