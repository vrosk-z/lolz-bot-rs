//! Thread references accepted from Telegram commands: bare ids and forum URLs.

use url::Url;

use super::ids::ThreadId;

/// Supported Lolzteam hosts for thread links.
const ALLOWED_HOSTS: &[&str] = &[
    "lolz.team",
    "www.lolz.team",
    "lolz.live",
    "www.lolz.live",
    "lolz.guru",
    "www.lolz.guru",
];

/// Thread reference parsing failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ThreadRefError {
    /// Input was empty.
    #[error("thread reference is empty")]
    Empty,
    /// Input was not a valid URL or numeric id.
    #[error("thread reference is not a thread id or Lolzteam thread URL")]
    InvalidUrl,
    /// URL host is not a Lolzteam forum host.
    #[error("thread URL host is not a Lolzteam forum")]
    UnsupportedHost,
    /// URL path is not a thread path.
    #[error("thread URL path is not /threads/<id>")]
    InvalidPath,
    /// Thread id was not a positive integer.
    #[error("thread id must be a positive integer")]
    InvalidId,
}

fn parse_id_segment(segment: &str) -> Option<i64> {
    if segment.chars().all(|ch| ch.is_ascii_digit()) && !segment.is_empty() {
        return segment.parse::<i64>().ok().filter(|value| *value > 0);
    }
    let (_, tail) = segment.rsplit_once('.')?;
    if tail.is_empty() || !tail.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    tail.parse::<i64>().ok().filter(|value| *value > 0)
}

/// Parse a thread id, `lolz.team/threads/<id>` URL, or slug URL into a [`ThreadId`].
///
/// Accepts `http`/`https`, optional scheme, and the `lolz.team`, `lolz.live`,
/// and `lolz.guru` hosts. Query strings and trailing path segments are ignored.
pub fn parse_thread_ref(input: &str) -> Result<ThreadId, ThreadRefError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ThreadRefError::Empty);
    }

    if !trimmed.contains("://") && !trimmed.contains('/') && !trimmed.contains('.') {
        let value = trimmed
            .parse::<i64>()
            .map_err(|_| ThreadRefError::InvalidId)?;
        return ThreadId::new(value).map_err(|_| ThreadRefError::InvalidId);
    }

    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let url = Url::parse(&candidate).map_err(|_| ThreadRefError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ThreadRefError::InvalidUrl);
    }
    let host = url.host_str().ok_or(ThreadRefError::InvalidUrl)?;
    if !ALLOWED_HOSTS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(host))
    {
        return Err(ThreadRefError::UnsupportedHost);
    }

    let mut segments = url.path_segments().ok_or(ThreadRefError::InvalidPath)?;
    let first = segments.next().ok_or(ThreadRefError::InvalidPath)?;
    if first != "threads" {
        return Err(ThreadRefError::InvalidPath);
    }
    let thread_segment = segments.next().ok_or(ThreadRefError::InvalidPath)?;
    let raw_id = parse_id_segment(thread_segment).ok_or(ThreadRefError::InvalidId)?;
    ThreadId::new(raw_id).map_err(|_| ThreadRefError::InvalidId)
}

/// Canonical public URL for a thread.
#[must_use]
pub fn canonical_thread_url(thread_id: ThreadId) -> String {
    format!("https://lolz.team/threads/{}/", thread_id.get())
}

/// Canonical public URL for a private conversation.
#[must_use]
pub fn canonical_conversation_url(conversation_id: i64) -> String {
    format!("https://lolz.team/conversations/{conversation_id}/")
}
