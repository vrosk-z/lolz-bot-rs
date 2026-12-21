//! Wire models for the Lolzteam forum API.

use serde::Deserialize;

use crate::domain::thread::ThreadInfo;

fn default_true() -> bool {
    true
}

fn default_visible() -> String {
    "visible".to_owned()
}

/// Response wrapper for thread listings.
#[derive(Debug, Clone, Deserialize)]
pub struct ThreadsResponse {
    /// Threads in the requested page.
    #[serde(default)]
    pub threads: Vec<ThreadDto>,
}

/// Response wrapper for a single thread.
#[derive(Debug, Clone, Deserialize)]
pub struct ThreadResponse {
    /// Thread object.
    pub thread: ThreadDto,
}

/// Response wrapper for posts.
#[derive(Debug, Clone, Deserialize)]
pub struct PostsResponse {
    /// Posts in the requested page.
    #[serde(default)]
    pub posts: Vec<PostDto>,
}

/// Response wrapper for a forum.
#[derive(Debug, Clone, Deserialize)]
pub struct ForumResponse {
    /// Forum object.
    pub forum: ForumDto,
}

/// Thread bump capability reported for the token owner.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BumpDto {
    /// Whether the owner can bump now.
    #[serde(default)]
    pub can: bool,
    /// Remaining paid bump items, when applicable.
    #[serde(default)]
    pub available_count: i64,
    /// API explanation when bumping is unavailable.
    #[serde(default)]
    pub error: Option<String>,
    /// Unix timestamp of the next available bump.
    #[serde(default)]
    pub next_available_time: Option<i64>,
}

/// Thread JSON object shared by listing and single-thread endpoints.
#[derive(Debug, Clone, Deserialize)]
pub struct ThreadDto {
    /// Thread identifier.
    #[serde(default)]
    pub thread_id: i64,
    /// Containing forum identifier.
    #[serde(default)]
    pub node_id: i64,
    /// Thread title.
    #[serde(default)]
    pub title: String,
    /// Author user identifier.
    #[serde(default)]
    pub user_id: i64,
    /// Author username.
    #[serde(default)]
    pub username: String,
    /// Public thread URL.
    #[serde(default)]
    pub view_url: String,
    /// Whether the thread is pinned.
    #[serde(default)]
    pub sticky: bool,
    /// Whether replies are open.
    #[serde(default = "default_true")]
    pub discussion_open: bool,
    /// Thread visibility state.
    #[serde(default = "default_visible")]
    pub discussion_state: String,
    /// Thread creation timestamp.
    #[serde(default)]
    pub post_date: i64,
    /// Last bump timestamp.
    #[serde(default)]
    pub last_bump_date: i64,
    /// Last post timestamp.
    #[serde(default)]
    pub last_post_date: i64,
    /// Last post identifier.
    #[serde(default)]
    pub last_post_id: i64,
    /// Reply count.
    #[serde(default)]
    pub reply_count: i64,
    /// Post count including the first post.
    #[serde(default)]
    pub post_count: i64,
    /// View count.
    #[serde(default)]
    pub view_count: i64,
    /// First post, when included.
    #[serde(default)]
    pub first_post: Option<PostDto>,
    /// Bump state for the token owner.
    #[serde(default)]
    pub bump: Option<BumpDto>,
}

impl From<&ThreadDto> for ThreadInfo {
    fn from(dto: &ThreadDto) -> Self {
        let sticky = dto.sticky;
        let is_open = !sticky && dto.discussion_open && dto.discussion_state == "visible";
        let bump = dto.bump.as_ref();
        let author_name = dto.username.trim();
        Self {
            thread_id: dto.thread_id,
            forum_id: dto.node_id,
            author_id: dto.user_id,
            author_name: if author_name.is_empty() {
                format!("uid:{}", dto.user_id)
            } else {
                author_name.to_owned()
            },
            title: dto.title.trim().to_owned(),
            view_url: dto.view_url.trim().to_owned(),
            sticky,
            is_open,
            post_date: dto.post_date,
            last_bump_date: dto.last_bump_date,
            last_post_id: dto.last_post_id,
            last_post_date: dto.last_post_date,
            reply_count: dto.reply_count,
            view_count: dto.view_count,
            bump_can: bump.is_some_and(|state| state.can),
            bump_next_available: bump.and_then(|state| state.next_available_time),
            bump_error: bump
                .and_then(|state| state.error.clone())
                .filter(|message| !message.trim().is_empty()),
        }
        .with_canonical_url()
    }
}

/// Forum post JSON object.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PostDto {
    /// Post identifier.
    #[serde(default)]
    pub post_id: i64,
    /// Containing thread identifier.
    #[serde(default)]
    pub thread_id: i64,
    /// Author user identifier.
    #[serde(default)]
    pub user_id: i64,
    /// Author username.
    #[serde(default)]
    pub username: String,
    /// Post creation timestamp.
    #[serde(default)]
    pub post_date: i64,
    /// Plain-text body.
    #[serde(default)]
    pub message_plain_text: String,
    /// Raw BBCode body.
    #[serde(default)]
    pub message: String,
    /// Whether this is the thread's first post.
    #[serde(default)]
    pub is_first_post: bool,
}

impl PostDto {
    /// Best available plain-text body.
    #[must_use]
    pub fn plain_text(&self) -> &str {
        if self.message_plain_text.trim().is_empty() {
            &self.message
        } else {
            &self.message_plain_text
        }
    }
}

/// Forum JSON object.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ForumDto {
    /// Forum identifier.
    #[serde(default)]
    pub node_id: i64,
    /// Forum title.
    #[serde(default)]
    pub title: String,
}

/// Successful bump response.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct BumpResponse {
    /// Status string returned by the API.
    #[serde(default)]
    pub status: String,
    /// Human-readable result message.
    #[serde(default)]
    pub message: String,
}
