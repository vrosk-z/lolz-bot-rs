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

/// User fields needed to resolve private-message recipients.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UserDto {
    /// User identifier.
    #[serde(default)]
    pub user_id: i64,
    /// Username.
    #[serde(default)]
    pub username: String,
}

/// Response wrapper for `/users/find`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FindUsersResponse {
    /// Matching users.
    #[serde(default)]
    pub users: Vec<UserDto>,
}

/// Participant summary embedded in a conversation.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ParticipantDto {
    /// User identifier.
    #[serde(default)]
    pub user_id: i64,
    /// Username.
    #[serde(default)]
    pub username: String,
}

/// Links returned with a conversation.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationLinksDto {
    /// Public conversation URL.
    #[serde(default)]
    pub permalink: String,
    /// Detail page URL.
    #[serde(default)]
    pub detail: String,
    /// Messages page URL.
    #[serde(default)]
    pub messages: String,
}

/// Forum private conversation metadata.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationDto {
    /// Conversation identifier.
    #[serde(default)]
    pub conversation_id: i64,
    /// Conversation title.
    #[serde(default)]
    pub conversation_title: String,
    /// Creator user identifier.
    #[serde(default)]
    pub creator_user_id: i64,
    /// Creator username.
    #[serde(default)]
    pub creator_username: String,
    /// Creation timestamp.
    #[serde(default)]
    pub conversation_create_date: i64,
    /// Last update timestamp.
    #[serde(default)]
    pub conversation_update_date: i64,
    /// Last read timestamp.
    #[serde(default)]
    pub conversation_last_read_date: i64,
    /// Online participant count.
    #[serde(default)]
    pub conversation_online_count: i64,
    /// Whether the conversation is starred.
    #[serde(default)]
    pub is_starred: i64,
    /// Whether the conversation is a group.
    #[serde(default)]
    pub is_group: i64,
    /// Unread marker reported by the API.
    #[serde(default)]
    pub is_unread: i64,
    /// Total message count.
    #[serde(default)]
    pub conversation_message_count: i64,
    /// Whether the conversation is new.
    #[serde(default)]
    pub conversation_is_new: bool,
    /// Whether the conversation is open.
    #[serde(default)]
    pub conversation_is_open: bool,
    /// Whether the conversation is deleted.
    #[serde(default)]
    pub conversation_is_deleted: bool,
    /// Other participant in a personal conversation.
    #[serde(default)]
    pub recipient: Option<ParticipantDto>,
    /// Participants of a group conversation.
    #[serde(default)]
    pub recipients: Vec<ParticipantDto>,
    /// Conversation links.
    #[serde(default)]
    pub links: ConversationLinksDto,
}

impl ConversationDto {
    /// Human title: API title, recipient username, or a generic label.
    #[must_use]
    pub fn display_title(&self) -> String {
        let title = self.conversation_title.trim();
        if !title.is_empty() {
            return title.to_owned();
        }
        if let Some(username) = self
            .recipient
            .as_ref()
            .map(|recipient| recipient.username.trim())
            .filter(|username| !username.is_empty())
        {
            return username.to_owned();
        }
        if let Some(username) = self
            .recipients
            .iter()
            .map(|recipient| recipient.username.trim())
            .find(|username| !username.is_empty())
        {
            return username.to_owned();
        }
        format!("Диалог {}", self.conversation_id)
    }

    /// Public URL, preferring the API permalink and falling back to the canonical route.
    #[must_use]
    pub fn public_url(&self) -> String {
        let permalink = self.links.permalink.trim();
        if permalink.starts_with("http://") || permalink.starts_with("https://") {
            permalink.to_owned()
        } else {
            crate::domain::thread_ref::canonical_conversation_url(self.conversation_id)
        }
    }

    /// Whether the API marks the conversation unread.
    #[must_use]
    pub const fn is_unread_now(&self) -> bool {
        self.is_unread != 0
    }

    /// Whether the conversation is a group chat.
    #[must_use]
    pub const fn is_group_chat(&self) -> bool {
        self.is_group != 0
    }
}

/// Response wrapper for `/conversations`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationsResponse {
    /// Conversations in the requested page.
    #[serde(default)]
    pub conversations: Vec<ConversationDto>,
}

/// Response wrapper for a single conversation.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationResponse {
    /// Conversation object.
    #[serde(default)]
    pub conversation: Option<ConversationDto>,
}

/// Forum private message.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationMessageDto {
    /// Message identifier.
    #[serde(default)]
    pub message_id: i64,
    /// Conversation identifier.
    #[serde(default)]
    pub conversation_id: i64,
    /// Creator user identifier.
    #[serde(default)]
    pub creator_user_id: i64,
    /// Creator username.
    #[serde(default)]
    pub creator_username: String,
    /// Creation timestamp.
    #[serde(default)]
    pub message_create_date: i64,
    /// Unread marker reported by the API.
    #[serde(default)]
    pub message_is_unread: i64,
    /// Whether the message is a system notice.
    #[serde(default)]
    pub message_is_system: bool,
    /// Last edit timestamp.
    #[serde(default)]
    pub message_edit_date: i64,
    /// Plain-text body.
    #[serde(default)]
    pub message_body_plain_text: String,
    /// Raw body.
    #[serde(default)]
    pub message_body: String,
}

impl ConversationMessageDto {
    /// Best available plain-text body.
    #[must_use]
    pub fn plain_text(&self) -> &str {
        if self.message_body_plain_text.trim().is_empty() {
            &self.message_body
        } else {
            &self.message_body_plain_text
        }
    }
}

/// Response wrapper for conversation messages.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationMessagesResponse {
    /// Messages in the requested page.
    #[serde(default)]
    pub messages: Vec<ConversationMessageDto>,
}

/// Response wrapper for a created message.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConversationMessageResponse {
    /// Created message.
    #[serde(default)]
    pub message: Option<ConversationMessageDto>,
}

/// Generic save response.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SaveChangesResponse {
    /// Status string.
    #[serde(default)]
    pub status: String,
    /// Human-readable result.
    #[serde(default)]
    pub message: String,
}
