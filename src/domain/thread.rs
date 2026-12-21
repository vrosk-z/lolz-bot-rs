//! Normalized thread metadata independent of the transport JSON shape.

use super::thread_ref::canonical_thread_url;

/// Thread data needed by bumping, subscriptions, and analytics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadInfo {
    /// Thread identifier.
    pub thread_id: i64,
    /// Containing forum identifier.
    pub forum_id: i64,
    /// Author user identifier.
    pub author_id: i64,
    /// Author username.
    pub author_name: String,
    /// Thread title.
    pub title: String,
    /// Canonical thread URL.
    pub view_url: String,
    /// Whether the thread is pinned in its forum.
    pub sticky: bool,
    /// Whether the thread is open for replies and not pinned.
    pub is_open: bool,
    /// Thread creation timestamp.
    pub post_date: i64,
    /// Last bump timestamp reported by the forum.
    pub last_bump_date: i64,
    /// Last post identifier.
    pub last_post_id: i64,
    /// Last post timestamp.
    pub last_post_date: i64,
    /// Reply count.
    pub reply_count: i64,
    /// View count.
    pub view_count: i64,
    /// Whether the viewer may bump the thread right now.
    pub bump_can: bool,
    /// Unix timestamp when the next bump becomes available.
    pub bump_next_available: Option<i64>,
    /// API explanation when bumping is unavailable.
    pub bump_error: Option<String>,
}

impl ThreadInfo {
    /// Ensure the URL is canonical when the API omits it.
    #[must_use]
    pub fn with_canonical_url(mut self) -> Self {
        if self.view_url.trim().is_empty() {
            if let Ok(id) = super::ids::ThreadId::new(self.thread_id) {
                self.view_url = canonical_thread_url(id);
            }
        }
        self
    }
}
