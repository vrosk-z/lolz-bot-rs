//! Sanitized Lolzteam API failures. Never contains tokens or request headers.

/// Lolzteam API error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LolzError {
    /// Token was rejected.
    #[error("lolz api rejected the token")]
    Unauthorized,
    /// Token lacks permission for the endpoint.
    #[error("lolz api forbade the request: {errors}")]
    Forbidden {
        /// API error messages.
        errors: String,
    },
    /// Resource does not exist.
    #[error("lolz api resource not found")]
    NotFound,
    /// API rate limit was hit.
    #[error("lolz api rate limited the request")]
    RateLimited {
        /// Server-provided retry delay in seconds.
        retry_after_sec: Option<i64>,
    },
    /// Request was rejected with validation or state errors.
    #[error("lolz api rejected the request: {errors}")]
    BadRequest {
        /// API error messages.
        errors: String,
    },
    /// Server-side failure.
    #[error("lolz api server error {status}")]
    Server {
        /// HTTP status code.
        status: u16,
    },
    /// Other non-success response.
    #[error("lolz api error {status}: {errors}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// API error messages.
        errors: String,
    },
    /// Request timed out.
    #[error("lolz api request timed out")]
    Timeout,
    /// Network transport failure.
    #[error("lolz api transport failed")]
    Transport,
    /// Response body was not valid JSON.
    #[error("lolz api response was malformed")]
    Decode,
}
