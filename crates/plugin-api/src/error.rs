use std::time::Duration;

/// A failure reported by the host's [`HttpClient`](crate::HttpClient).
///
/// Only transport problems go here. An HTTP 404 or 410 is still a successful exchange: it
/// comes back as an [`HttpResponse`](crate::HttpResponse) and the plugin decides what it means.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    #[error("network error: {0}")]
    Network(String),
    #[error("request timed out")]
    Timeout,
    #[error("request was cancelled")]
    Cancelled,
}

/// Everything a plugin can report. The variant tells the host what to do next.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServiceError {
    /// Credentials are missing, wrong or expired. The host should ask the user to sign in again.
    #[error("authentication failed: {0}")]
    Auth(String),

    /// The track, album or playlist does not exist on this service.
    #[error("not found: {0}")]
    NotFound(String),

    /// The item exists but this account cannot download it (region, rights, sample-only).
    /// Another route will not help, so the host skips it.
    #[error("not available: {0}")]
    Unavailable(String),

    /// This route cannot serve the track right now (endpoint retired, signature rejected,
    /// unexpected stream format). The host should try the next route.
    #[error("route failed: {0}")]
    RouteFailed(String),

    /// The service asked us to slow down.
    #[error("rate limited")]
    RateLimited { retry_after: Option<Duration> },

    /// The response did not have the shape the plugin expects: the API probably changed.
    #[error("unexpected response: {0}")]
    Parse(String),

    /// Downloaded bytes could not be decrypted or failed a length or format check.
    #[error("decryption failed: {0}")]
    Decrypt(String),

    /// The plugin does not support this operation (see [`Capabilities`](crate::Capabilities)).
    #[error("not supported by this service: {0}")]
    Unsupported(String),

    /// The host's HTTP client failed.
    #[error(transparent)]
    Http(#[from] HttpError),
}

impl ServiceError {
    /// Should the host give up on this route and try the next one?
    ///
    /// True when the failure belongs to the route (how we fetched the track), not to the
    /// track, the account or the network. A changed response shape or a decryption failure
    /// counts as route trouble: the other route uses different endpoints and formats.
    pub fn try_next_route(&self) -> bool {
        matches!(
            self,
            Self::RouteFailed(_) | Self::Parse(_) | Self::Decrypt(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_route_level_failures_fall_back() {
        assert!(ServiceError::RouteFailed("410".into()).try_next_route());
        assert!(ServiceError::Parse("no url".into()).try_next_route());
        assert!(ServiceError::Decrypt("bad length".into()).try_next_route());

        assert!(!ServiceError::Auth("expired".into()).try_next_route());
        assert!(!ServiceError::NotFound("1".into()).try_next_route());
        assert!(!ServiceError::Unavailable("region".into()).try_next_route());
        assert!(!ServiceError::RateLimited { retry_after: None }.try_next_route());
        assert!(!ServiceError::Http(HttpError::Timeout).try_next_route());
    }
}
