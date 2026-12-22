//! Sanitized Telegram Bot API failures.

/// Telegram transport or API error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TelegramError {
    /// Token was rejected.
    #[error("telegram rejected the bot token")]
    Unauthorized,
    /// Another process is polling the same token.
    #[error("telegram polling conflict")]
    Conflict,
    /// Telegram rate limited the request.
    #[error("telegram rate limited the request")]
    RateLimited {
        /// Suggested retry delay in seconds.
        retry_after: Option<u32>,
    },
    /// Bot lacks permission for the operation.
    #[error("telegram forbade the operation")]
    Forbidden,
    /// Telegram rejected request parameters.
    #[error("telegram rejected the request: {description}")]
    BadRequest {
        /// Sanitized API error description.
        description: String,
    },
    /// Telegram server failure.
    #[error("telegram server failure")]
    Server,
    /// Other Telegram API error code.
    #[error("telegram api error {code}")]
    Api {
        /// Error code returned by Telegram.
        code: u16,
    },
    /// Request timed out.
    #[error("telegram request timed out")]
    Timeout,
    /// Connection failed.
    #[error("telegram connection failed")]
    Connect,
    /// Other transport failure.
    #[error("telegram transport failed")]
    Transport,
    /// Response could not be decoded.
    #[error("telegram response was malformed")]
    Decode,
}

impl TelegramError {
    /// Whether the token is no longer accepted.
    #[must_use]
    pub const fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized)
    }

    /// Suggested retry delay when rate limited.
    #[must_use]
    pub const fn retry_after(&self) -> Option<u32> {
        match self {
            Self::RateLimited { retry_after } => *retry_after,
            _ => None,
        }
    }
}
